//! Anthropic Messages adapter.
//!
//! Wire mapping (upstream SSE event -> [`StreamEvent`]):
//!
//! | Anthropic event | StreamEvent |
//! | --- | --- |
//! | first decoded frame | [`StreamEvent::Started`] (requested model) |
//! | `message_start` -> `message.usage` | [`StreamEvent::Usage`] |
//! | `content_block_start` with `content_block.type == "tool_use"` | [`StreamEvent::ToolCallDelta`] carrying `id` / `name` |
//! | `content_block_delta` -> `text_delta` | [`StreamEvent::TextDelta`] |
//! | `content_block_delta` -> `thinking_delta` | [`StreamEvent::ReasoningDelta`] |
//! | `content_block_delta` -> `input_json_delta` | [`StreamEvent::ToolCallDelta`] (accumulated per block `index`) |
//! | `content_block_stop` | [`StreamEvent::ToolCallComplete`] for a tool block |
//! | `message_delta` -> `delta.stop_reason` | [`StreamEvent::Finished`] |
//! | `message_delta` -> `usage` | [`StreamEvent::Usage`] (final counts) |
//! | `message_stop` | end of stream (pending tool calls flushed) |
//! | `ping`, `signature_delta`, unknown events | ignored |
//!
//! The transport half (`stream_chat`) and the decoding half
//! ([`decode_anthropic_chunk`], [`AnthropicStreamDecoder`]) are separate so the
//! decoding logic is testable offline from `.sse` fixtures.

use std::collections::BTreeMap;
use std::fmt;

use async_trait::async_trait;
use lanting_types::{Part, Role};
use serde_json::{Map, Value, json};

use crate::capabilities::capabilities_for;
use crate::openai::parse_tool_args;
use crate::sse::SseFrame;
use crate::transport::{FrameDecoder, send_stream};
use crate::{
    ChatMessage, ChatRequest, EmbedRequest, EventStream, ModelCapabilities, ModelProvider,
    ProviderError, StreamEvent, ToolSpec,
};

/// Value of the `anthropic-version` header sent with every request.
pub const ANTHROPIC_VERSION: &str = "2023-06-01";

/// `max_tokens` is mandatory on the Messages API; this value is used when the
/// caller does not specify a limit.
pub const DEFAULT_MAX_TOKENS: u32 = 4096;

/// Adapter for the Anthropic Messages API.
pub struct AnthropicProvider {
    api_key: String,
    base_url: String,
    client: reqwest::Client,
}

impl fmt::Debug for AnthropicProvider {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // Never render the credential, even accidentally through `{:?}`.
        f.debug_struct("AnthropicProvider")
            .field("base_url", &self.base_url)
            .field("api_key", &"<redacted>")
            .finish()
    }
}

impl AnthropicProvider {
    /// Default API root, used when `base_url` is empty.
    ///
    /// The `/v1/messages` path is appended to it, so a custom `base_url` must
    /// not include the `/v1` suffix.
    pub const DEFAULT_BASE_URL: &'static str = "https://api.anthropic.com";

    /// Builds a provider for `base_url`. An empty `base_url` falls back to
    /// [`Self::DEFAULT_BASE_URL`].
    pub fn new(api_key: impl Into<String>, base_url: impl Into<String>) -> Self {
        let base_url = normalize_base_url(&base_url.into());
        Self {
            api_key: api_key.into(),
            base_url,
            client: reqwest::Client::new(),
        }
    }

    /// Replaces the HTTP client (proxy settings, timeouts, test transports).
    pub fn with_client(mut self, client: reqwest::Client) -> Self {
        self.client = client;
        self
    }

    /// Base URL requests are issued against, without a trailing slash.
    pub fn base_url(&self) -> &str {
        &self.base_url
    }

    /// URL of the `POST /v1/messages` endpoint.
    pub fn messages_url(&self) -> String {
        format!("{}/v1/messages", self.base_url)
    }
}

fn normalize_base_url(base_url: &str) -> String {
    let trimmed = base_url.trim().trim_end_matches('/');
    if trimmed.is_empty() {
        AnthropicProvider::DEFAULT_BASE_URL.to_owned()
    } else {
        trimmed.to_owned()
    }
}

/// Encodes a [`ChatRequest`] into an Anthropic Messages request body.
///
/// Message parts map as follows:
///
/// * `req.system` and every `Role::System` message -> the top level `system`
///   string (Anthropic keeps the system prompt out of `messages`);
/// * `Part::Text` -> a `text` content block;
/// * `Part::Image` -> an `image` block with a `url` source;
/// * `Part::Video` -> a `text` block carrying the video URL;
/// * `Part::File` -> a `text` block carrying the name, MIME type and URL;
/// * `Part::ToolCall` -> a `tool_use` block (`input` is always an object);
/// * `Part::ToolResult` -> a `tool_result` block inside a `user` message;
/// * `Part::Reasoning` -> dropped (reasoning is never replayed upstream).
///
/// Consecutive messages with the same role are merged, because the Messages
/// API expects alternating `user` / `assistant` turns. `max_tokens` is always
/// present: it falls back to [`DEFAULT_MAX_TOKENS`].
pub fn build_messages_body(req: &ChatRequest) -> Value {
    let mut system_parts: Vec<String> = Vec::new();
    if let Some(system) = req.system.as_deref().filter(|text| !text.is_empty()) {
        system_parts.push(system.to_owned());
    }

    let mut messages: Vec<(&'static str, Vec<Value>)> = Vec::new();
    for message in &req.messages {
        let role = match message.role {
            Role::Assistant => "assistant",
            // Anthropic only knows `user` and `assistant`; tool results travel
            // as `tool_result` blocks of a user message.
            Role::User | Role::Tool => "user",
            Role::System => {
                let text = join_text(&message.parts);
                if !text.is_empty() {
                    system_parts.push(text);
                }
                continue;
            }
        };

        let blocks = encode_message(message);
        if blocks.is_empty() {
            continue;
        }
        match messages.last_mut() {
            Some((last_role, last_blocks)) if *last_role == role => last_blocks.extend(blocks),
            _ => messages.push((role, blocks)),
        }
    }

    let messages: Vec<Value> = messages
        .into_iter()
        .map(|(role, blocks)| finalize_message(role, blocks))
        .collect();

    let mut body = Map::new();
    body.insert("model".to_owned(), json!(req.model));
    let thinking_budget = req.reasoning_effort.and_then(|effort| {
        capabilities_for("anthropic", &req.model)
            .reasoning
            .then_some(match effort {
                crate::ReasoningEffort::Minimal => 1024,
                crate::ReasoningEffort::Low => 2048,
                crate::ReasoningEffort::Medium => 4096,
                crate::ReasoningEffort::High => 8192,
            })
    });
    let max_tokens = req
        .max_output_tokens
        .filter(|tokens| *tokens > 0)
        .unwrap_or(DEFAULT_MAX_TOKENS);
    let max_tokens = match thinking_budget {
        Some(budget) => max_tokens.max(budget + 4096),
        None => max_tokens,
    };
    body.insert("max_tokens".to_owned(), json!(max_tokens));
    body.insert("stream".to_owned(), json!(true));
    body.insert("messages".to_owned(), Value::Array(messages));
    if !system_parts.is_empty() {
        body.insert("system".to_owned(), json!(system_parts.join("\n\n")));
    }
    if !req.tools.is_empty() {
        let tools: Vec<Value> = req.tools.iter().map(encode_tool).collect();
        body.insert("tools".to_owned(), Value::Array(tools));
    }
    if let Some(budget) = thinking_budget {
        body.insert(
            "thinking".to_owned(),
            json!({ "type": "enabled", "budget_tokens": budget }),
        );
    } else if let Some(temperature) = req.temperature {
        body.insert("temperature".to_owned(), json!(temperature));
    }
    Value::Object(body)
}

fn join_text(parts: &[Part]) -> String {
    parts
        .iter()
        .filter_map(|part| match part {
            Part::Text { text } | Part::Attachment { text, .. } => Some(text.as_str()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn encode_message(message: &ChatMessage) -> Vec<Value> {
    let mut blocks = Vec::new();
    for part in &message.parts {
        match part {
            Part::Text { text } => blocks.push(json!({ "type": "text", "text": text })),
            Part::Reasoning { .. } => {}
            Part::Image { url } => blocks.push(json!({
                "type": "image",
                "source": { "type": "url", "url": url },
            })),
            Part::Video { url } => blocks.push(json!({
                "type": "text",
                "text": format!("[video] {url}"),
            })),
            Part::File { name, url, mime } => blocks.push(json!({
                "type": "text",
                "text": format!("[file: {name} ({mime})] {url}"),
            })),
            Part::Attachment { name, mime, text } => blocks.push(json!({
                "type": "text",
                "text": format!("[attachment: {name} ({mime})]\n{text}"),
            })),
            Part::ToolCall { id, name, args } => blocks.push(json!({
                "type": "tool_use",
                "id": id,
                "name": name,
                "input": tool_input(args),
            })),
            Part::ToolResult {
                id,
                content,
                is_error,
            } => {
                let mut block = json!({
                    "type": "tool_result",
                    "tool_use_id": id,
                    "content": content,
                });
                if *is_error {
                    block["is_error"] = json!(true);
                }
                blocks.push(block);
            }
        }
    }
    blocks
}

/// Anthropic requires `tool_use.input` to be an object: string arguments are
/// parsed, and anything that is not an object degrades to `{}` instead of
/// failing the whole request.
fn tool_input(args: &Value) -> Value {
    match args {
        Value::Object(_) => args.clone(),
        Value::String(text) => match serde_json::from_str::<Value>(text) {
            Ok(Value::Object(map)) => Value::Object(map),
            _ => Value::Object(Map::new()),
        },
        _ => Value::Object(Map::new()),
    }
}

/// Text-only messages collapse to a plain string, which is the shape Anthropic
/// documents for simple turns.
fn finalize_message(role: &str, blocks: Vec<Value>) -> Value {
    let text_only = blocks
        .iter()
        .all(|block| block.get("type").and_then(Value::as_str) == Some("text"));
    if text_only {
        let text = blocks
            .iter()
            .filter_map(|block| block.get("text").and_then(Value::as_str))
            .collect::<Vec<_>>()
            .join("\n");
        json!({ "role": role, "content": text })
    } else {
        json!({ "role": role, "content": blocks })
    }
}

fn encode_tool(tool: &ToolSpec) -> Value {
    json!({
        "name": tool.name,
        "description": tool.description,
        "input_schema": tool.schema,
    })
}

fn parse_frame(frame: &SseFrame) -> Result<Option<Value>, ProviderError> {
    let data = frame.data.trim();
    if data.is_empty() {
        return Ok(None);
    }
    let value: Value = serde_json::from_str(data)
        .map_err(|err| ProviderError::Decode(format!("invalid anthropic chunk: {err}")))?;
    Ok(Some(value))
}

fn event_kind<'a>(frame: &'a SseFrame, value: &'a Value) -> &'a str {
    value
        .get("type")
        .and_then(Value::as_str)
        .or(frame.event.as_deref())
        .unwrap_or_default()
}

fn non_empty(value: Option<&Value>) -> Option<&str> {
    value
        .and_then(Value::as_str)
        .filter(|text| !text.is_empty())
}

fn block_index(value: &Value) -> u32 {
    value
        .get("index")
        .and_then(Value::as_u64)
        .unwrap_or(0)
        .min(u64::from(u32::MAX)) as u32
}

fn token_count(usage: &Value, field: &str) -> u32 {
    usage
        .get(field)
        .and_then(Value::as_u64)
        .unwrap_or(0)
        .min(u64::from(u32::MAX)) as u32
}

fn usage_event(usage: &Value) -> StreamEvent {
    StreamEvent::Usage {
        input_tokens: token_count(usage, "input_tokens"),
        output_tokens: token_count(usage, "output_tokens"),
    }
}

fn upstream_error(value: &Value) -> ProviderError {
    let message = value
        .pointer("/error/message")
        .and_then(Value::as_str)
        .or_else(|| value.get("message").and_then(Value::as_str))
        .map(str::to_owned)
        .unwrap_or_else(|| value.to_string());
    ProviderError::Decode(format!("upstream error: {message}"))
}

/// Decodes one Anthropic SSE frame into the events that need no cross-frame
/// state.
///
/// Tool call fragments are reported as [`StreamEvent::ToolCallDelta`];
/// accumulation into [`StreamEvent::ToolCallComplete`] is
/// [`AnthropicStreamDecoder`]'s job. Frames that carry no event (`ping`,
/// `content_block_stop`, `message_stop`, unknown event types) yield no events,
/// and a `message_delta` usage block that omits `input_tokens` reports `0`
/// here — the stateful decoder fills it in from `message_start`.
pub fn decode_anthropic_chunk(frame: &SseFrame) -> Result<Vec<StreamEvent>, ProviderError> {
    match parse_frame(frame)? {
        Some(value) => decode_value(frame, &value),
        None => Ok(Vec::new()),
    }
}

fn decode_value(frame: &SseFrame, value: &Value) -> Result<Vec<StreamEvent>, ProviderError> {
    let mut events = Vec::new();

    match event_kind(frame, value) {
        "error" => return Err(upstream_error(value)),
        "message_start" => {
            if let Some(usage) = value
                .pointer("/message/usage")
                .filter(|usage| !usage.is_null())
            {
                events.push(usage_event(usage));
            }
        }
        "content_block_start" => {
            if let Some(block) = value.get("content_block")
                && block.get("type").and_then(Value::as_str) == Some("tool_use")
            {
                events.push(StreamEvent::ToolCallDelta {
                    index: block_index(value),
                    id: non_empty(block.get("id")).map(str::to_owned),
                    name: non_empty(block.get("name")).map(str::to_owned),
                    args_delta: String::new(),
                });
            }
        }
        "content_block_delta" => {
            let index = block_index(value);
            let Some(delta) = value.get("delta") else {
                return Ok(events);
            };
            match delta
                .get("type")
                .and_then(Value::as_str)
                .unwrap_or_default()
            {
                "text_delta" => {
                    if let Some(text) = non_empty(delta.get("text")) {
                        events.push(StreamEvent::TextDelta {
                            text: text.to_owned(),
                        });
                    }
                }
                "thinking_delta" => {
                    if let Some(text) = non_empty(delta.get("thinking")) {
                        events.push(StreamEvent::ReasoningDelta {
                            text: text.to_owned(),
                        });
                    }
                }
                "input_json_delta" => {
                    let args_delta = delta
                        .get("partial_json")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_owned();
                    events.push(StreamEvent::ToolCallDelta {
                        index,
                        id: None,
                        name: None,
                        args_delta,
                    });
                }
                // `signature_delta` and future delta types carry no normalized
                // counterpart.
                _ => {}
            }
        }
        "message_delta" => {
            if let Some(reason) = non_empty(value.pointer("/delta/stop_reason")) {
                events.push(StreamEvent::Finished {
                    stop_reason: reason.to_owned(),
                });
            }
            if let Some(usage) = value.get("usage").filter(|usage| !usage.is_null()) {
                events.push(usage_event(usage));
            }
        }
        // `ping`, `content_block_stop`, `message_stop` and unknown events are
        // handled by the stateful decoder or ignored.
        _ => {}
    }

    Ok(events)
}

#[derive(Debug, Default)]
struct PendingToolCall {
    id: Option<String>,
    name: Option<String>,
    args: String,
}

/// Stateful decoder turning a sequence of Anthropic SSE frames into one
/// normalized stream.
///
/// It emits [`StreamEvent::Started`] before the first event, accumulates
/// `input_json_delta` fragments per content block `index`, flushes them as
/// [`StreamEvent::ToolCallComplete`] on `content_block_stop` (and on
/// `message_stop` for streams that omit the block stop), and carries the
/// `message_start` input token count into the final `message_delta` usage
/// event when that delta omits it.
#[derive(Debug)]
pub struct AnthropicStreamDecoder {
    model: String,
    started: bool,
    done: bool,
    input_tokens: u32,
    tools: BTreeMap<u32, PendingToolCall>,
}

impl AnthropicStreamDecoder {
    /// Creates a decoder that reports `model` in [`StreamEvent::Started`].
    pub fn new(model: impl Into<String>) -> Self {
        Self {
            model: model.into(),
            started: false,
            done: false,
            input_tokens: 0,
            tools: BTreeMap::new(),
        }
    }

    /// Whether the `message_stop` event has been observed.
    pub fn is_done(&self) -> bool {
        self.done
    }

    /// Decodes one frame, returning the events it produced.
    pub fn decode(&mut self, frame: &SseFrame) -> Result<Vec<StreamEvent>, ProviderError> {
        let mut events = Vec::new();
        if !self.started {
            self.started = true;
            events.push(StreamEvent::Started {
                model: self.model.clone(),
            });
        }

        let Some(value) = parse_frame(frame)? else {
            return Ok(events);
        };

        match event_kind(frame, &value) {
            "error" => return Err(upstream_error(&value)),
            "content_block_stop" => {
                let index = block_index(&value);
                if let Some(call) = self.tools.remove(&index) {
                    events.push(complete_tool_call(index, call));
                }
                return Ok(events);
            }
            "message_stop" => {
                self.done = true;
                events.extend(self.flush_tools());
                return Ok(events);
            }
            _ => {}
        }

        for event in decode_value(frame, &value)? {
            match event {
                StreamEvent::ToolCallDelta {
                    index,
                    id,
                    name,
                    args_delta,
                } => {
                    let entry = self.tools.entry(index).or_default();
                    if let Some(id) = &id {
                        entry.id = Some(id.clone());
                    }
                    if let Some(name) = &name {
                        entry.name = Some(name.clone());
                    }
                    entry.args.push_str(&args_delta);
                    events.push(StreamEvent::ToolCallDelta {
                        index,
                        id,
                        name,
                        args_delta,
                    });
                }
                StreamEvent::Usage {
                    input_tokens,
                    output_tokens,
                } => {
                    if input_tokens > 0 {
                        self.input_tokens = input_tokens;
                    }
                    events.push(StreamEvent::Usage {
                        input_tokens: if input_tokens == 0 {
                            self.input_tokens
                        } else {
                            input_tokens
                        },
                        output_tokens,
                    });
                }
                StreamEvent::Finished { stop_reason } => {
                    events.extend(self.flush_tools());
                    events.push(StreamEvent::Finished { stop_reason });
                }
                other => events.push(other),
            }
        }

        Ok(events)
    }

    fn flush_tools(&mut self) -> Vec<StreamEvent> {
        let pending = std::mem::take(&mut self.tools);
        pending
            .into_iter()
            .map(|(index, call)| complete_tool_call(index, call))
            .collect()
    }
}

fn complete_tool_call(index: u32, call: PendingToolCall) -> StreamEvent {
    StreamEvent::ToolCallComplete {
        index,
        id: call.id.unwrap_or_else(|| format!("call_{index}")),
        name: call.name.unwrap_or_default(),
        args: parse_tool_args(&call.args),
    }
}

impl FrameDecoder for AnthropicStreamDecoder {
    fn decode(&mut self, frame: &SseFrame) -> Result<Vec<StreamEvent>, ProviderError> {
        AnthropicStreamDecoder::decode(self, frame)
    }

    fn is_done(&self) -> bool {
        AnthropicStreamDecoder::is_done(self)
    }
}

#[async_trait]
impl ModelProvider for AnthropicProvider {
    fn name(&self) -> &'static str {
        "anthropic"
    }

    fn capabilities(&self, model: &str) -> ModelCapabilities {
        capabilities_for("anthropic", model)
    }

    /// Issues `POST {base_url}/v1/messages` with `stream: true`.
    ///
    /// Cancellation works like the OpenAI adapter: the returned [`EventStream`]
    /// owns the response body, so dropping it drops the upstream connection.
    async fn stream_chat(&self, req: ChatRequest) -> Result<EventStream, ProviderError> {
        let url = self.messages_url();
        let body = build_messages_body(&req);
        let decoder = AnthropicStreamDecoder::new(req.model);
        let request = self
            .client
            .post(&url)
            .header("x-api-key", &self.api_key)
            .header("anthropic-version", ANTHROPIC_VERSION)
            .json(&body);
        send_stream(request, decoder).await
    }

    async fn embed(&self, _req: EmbedRequest) -> Result<Vec<Vec<f32>>, ProviderError> {
        Err(ProviderError::Unsupported(
            "anthropic provider does not implement embeddings".to_owned(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sse::parse_all;

    const TEXT_SSE: &[u8] = include_bytes!("../tests/fixtures/anthropic_text.sse");
    const THINKING_SSE: &[u8] = include_bytes!("../tests/fixtures/anthropic_thinking.sse");
    const TOOL_USE_SSE: &[u8] = include_bytes!("../tests/fixtures/anthropic_tool_use.sse");

    fn decode_fixture(bytes: &[u8], model: &str) -> Vec<StreamEvent> {
        let mut decoder = AnthropicStreamDecoder::new(model);
        let mut events = Vec::new();
        for frame in parse_all(bytes) {
            events.extend(decoder.decode(&frame).expect("frame decodes"));
        }
        events
    }

    fn started(model: &str) -> StreamEvent {
        StreamEvent::Started {
            model: model.to_owned(),
        }
    }

    #[test]
    fn text_stream_decodes_to_deltas_usage_and_finish() {
        let events = decode_fixture(TEXT_SSE, "claude-sonnet-4-5");
        assert_eq!(
            events,
            vec![
                started("claude-sonnet-4-5"),
                StreamEvent::Usage {
                    input_tokens: 25,
                    output_tokens: 1,
                },
                StreamEvent::TextDelta {
                    text: "Hello".to_owned(),
                },
                StreamEvent::TextDelta {
                    text: ", world".to_owned(),
                },
                StreamEvent::Finished {
                    stop_reason: "end_turn".to_owned(),
                },
                StreamEvent::Usage {
                    input_tokens: 25,
                    output_tokens: 12,
                },
            ]
        );
    }

    #[test]
    fn thinking_deltas_map_to_reasoning_and_signatures_are_ignored() {
        let events = decode_fixture(THINKING_SSE, "claude-sonnet-4-5");
        assert_eq!(
            events,
            vec![
                started("claude-sonnet-4-5"),
                StreamEvent::Usage {
                    input_tokens: 18,
                    output_tokens: 1,
                },
                StreamEvent::ReasoningDelta {
                    text: "Let me ".to_owned(),
                },
                StreamEvent::ReasoningDelta {
                    text: "think.".to_owned(),
                },
                StreamEvent::TextDelta {
                    text: "Answer".to_owned(),
                },
                StreamEvent::Finished {
                    stop_reason: "end_turn".to_owned(),
                },
                StreamEvent::Usage {
                    input_tokens: 18,
                    output_tokens: 9,
                },
            ]
        );
    }

    #[test]
    fn reasoning_effort_enables_extended_thinking_with_a_budget() {
        let req = ChatRequest {
            model: "claude-sonnet-4-5".to_owned(),
            system: None,
            messages: vec![ChatMessage::new(
                Role::User,
                vec![Part::Text {
                    text: "think".to_owned(),
                }],
            )],
            tools: Vec::new(),
            max_output_tokens: None,
            temperature: Some(0.2),
            reasoning_effort: Some(crate::ReasoningEffort::High),
        };
        let body = build_messages_body(&req);
        assert_eq!(body["thinking"]["type"], json!("enabled"));
        assert_eq!(body["thinking"]["budget_tokens"], json!(8192));
        assert!(body["max_tokens"].as_u64().unwrap() > 8192);
        assert!(body.get("temperature").is_none());
    }

    #[test]
    fn tool_use_stream_accumulates_and_completes_per_block() {
        let events = decode_fixture(TOOL_USE_SSE, "claude-sonnet-4-5");
        assert_eq!(
            events,
            vec![
                started("claude-sonnet-4-5"),
                StreamEvent::Usage {
                    input_tokens: 40,
                    output_tokens: 1,
                },
                StreamEvent::ToolCallDelta {
                    index: 0,
                    id: Some("toolu_test_1".to_owned()),
                    name: Some("get_weather".to_owned()),
                    args_delta: String::new(),
                },
                StreamEvent::ToolCallDelta {
                    index: 0,
                    id: None,
                    name: None,
                    args_delta: "{\"city\":".to_owned(),
                },
                StreamEvent::ToolCallDelta {
                    index: 0,
                    id: None,
                    name: None,
                    args_delta: "\"Paris\"}".to_owned(),
                },
                StreamEvent::ToolCallComplete {
                    index: 0,
                    id: "toolu_test_1".to_owned(),
                    name: "get_weather".to_owned(),
                    args: json!({ "city": "Paris" }),
                },
                StreamEvent::ToolCallDelta {
                    index: 1,
                    id: Some("toolu_test_2".to_owned()),
                    name: Some("get_time".to_owned()),
                    args_delta: String::new(),
                },
                StreamEvent::ToolCallDelta {
                    index: 1,
                    id: None,
                    name: None,
                    args_delta: "{\"tz\":\"UTC\"}".to_owned(),
                },
                StreamEvent::ToolCallComplete {
                    index: 1,
                    id: "toolu_test_2".to_owned(),
                    name: "get_time".to_owned(),
                    args: json!({ "tz": "UTC" }),
                },
                StreamEvent::Finished {
                    stop_reason: "tool_use".to_owned(),
                },
                StreamEvent::Usage {
                    input_tokens: 40,
                    output_tokens: 30,
                },
            ]
        );
    }

    #[test]
    fn chunked_byte_feed_matches_single_shot_decode() {
        let expected = decode_fixture(TOOL_USE_SSE, "claude-sonnet-4-5");

        let mut parser = crate::sse::SseParser::new();
        let mut decoder = AnthropicStreamDecoder::new("claude-sonnet-4-5");
        let mut events = Vec::new();
        for chunk in TOOL_USE_SSE.chunks(7) {
            for frame in parser.push(chunk) {
                events.extend(decoder.decode(&frame).expect("frame decodes"));
            }
        }
        for frame in parser.finish() {
            events.extend(decoder.decode(&frame).expect("frame decodes"));
        }

        assert_eq!(events, expected);
    }

    #[test]
    fn decoder_reports_done_on_message_stop() {
        let mut decoder = AnthropicStreamDecoder::new("claude-sonnet-4-5");
        let stop = SseFrame {
            event: Some("message_stop".to_owned()),
            data: "{\"type\":\"message_stop\"}".to_owned(),
            id: None,
        };
        let events = decoder.decode(&stop).unwrap();
        assert!(decoder.is_done());
        assert_eq!(events, vec![started("claude-sonnet-4-5")]);
    }

    #[test]
    fn message_stop_flushes_tool_calls_that_never_stopped() {
        let mut decoder = AnthropicStreamDecoder::new("claude-sonnet-4-5");
        let start = SseFrame {
            event: None,
            data: json!({
                "type": "content_block_start",
                "index": 0,
                "content_block": { "type": "tool_use", "id": "toolu_1", "name": "shell", "input": {} }
            })
            .to_string(),
            id: None,
        };
        decoder.decode(&start).unwrap();

        let delta = SseFrame {
            event: None,
            data: json!({
                "type": "content_block_delta",
                "index": 0,
                "delta": { "type": "input_json_delta", "partial_json": "{\"cmd\":\"ls\"}" }
            })
            .to_string(),
            id: None,
        };
        decoder.decode(&delta).unwrap();

        let stop = SseFrame {
            event: None,
            data: "{\"type\":\"message_stop\"}".to_owned(),
            id: None,
        };
        let events = decoder.decode(&stop).unwrap();
        assert_eq!(
            events,
            vec![StreamEvent::ToolCallComplete {
                index: 0,
                id: "toolu_1".to_owned(),
                name: "shell".to_owned(),
                args: json!({ "cmd": "ls" }),
            }]
        );
    }

    #[test]
    fn message_delta_without_usage_emits_only_finished() {
        let frame = SseFrame {
            event: None,
            data: json!({
                "type": "message_delta",
                "delta": { "stop_reason": "max_tokens", "stop_sequence": null }
            })
            .to_string(),
            id: None,
        };
        assert_eq!(
            decode_anthropic_chunk(&frame).unwrap(),
            vec![StreamEvent::Finished {
                stop_reason: "max_tokens".to_owned(),
            }]
        );
    }

    #[test]
    fn ping_and_empty_frames_yield_no_events() {
        let ping = SseFrame {
            event: Some("ping".to_owned()),
            data: "{\"type\":\"ping\"}".to_owned(),
            id: None,
        };
        assert!(decode_anthropic_chunk(&ping).unwrap().is_empty());
        assert!(
            decode_anthropic_chunk(&SseFrame::default())
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn error_frame_is_surfaced_as_a_decode_error() {
        let frame = SseFrame {
            event: Some("error".to_owned()),
            data: json!({
                "type": "error",
                "error": { "type": "overloaded_error", "message": "Overloaded" }
            })
            .to_string(),
            id: None,
        };
        match decode_anthropic_chunk(&frame) {
            Err(ProviderError::Decode(message)) => {
                assert!(message.contains("Overloaded"), "{message}");
            }
            other => panic!("expected decode error, got {other:?}"),
        }
    }

    #[test]
    fn invalid_json_frame_is_a_decode_error() {
        let frame = SseFrame {
            event: None,
            data: "{not json".to_owned(),
            id: None,
        };
        match decode_anthropic_chunk(&frame) {
            Err(ProviderError::Decode(message)) => {
                assert!(message.contains("invalid anthropic chunk"), "{message}");
            }
            other => panic!("expected decode error, got {other:?}"),
        }
    }

    #[test]
    fn request_body_maps_system_messages_tools_and_tool_results() {
        let req = ChatRequest {
            model: "claude-sonnet-4-5".to_owned(),
            system: Some("be brief".to_owned()),
            messages: vec![
                ChatMessage::new(
                    Role::System,
                    vec![Part::Text {
                        text: "stay in character".to_owned(),
                    }],
                ),
                ChatMessage::new(
                    Role::User,
                    vec![Part::Text {
                        text: "hello".to_owned(),
                    }],
                ),
                ChatMessage::new(
                    Role::Assistant,
                    vec![
                        Part::Reasoning {
                            text: "hidden".to_owned(),
                        },
                        Part::Text {
                            text: "checking".to_owned(),
                        },
                        Part::ToolCall {
                            id: "toolu_1".to_owned(),
                            name: "shell".to_owned(),
                            args: json!({ "cmd": "ls" }),
                        },
                    ],
                ),
                ChatMessage::new(
                    Role::Tool,
                    vec![Part::ToolResult {
                        id: "toolu_1".to_owned(),
                        content: "total 0".to_owned(),
                        is_error: true,
                    }],
                ),
            ],
            tools: vec![ToolSpec {
                name: "shell".to_owned(),
                description: "run a command".to_owned(),
                schema: json!({ "type": "object" }),
            }],
            max_output_tokens: Some(256),
            temperature: Some(0.5),
            reasoning_effort: None,
        };

        let body = build_messages_body(&req);
        assert_eq!(body["model"], json!("claude-sonnet-4-5"));
        assert_eq!(body["stream"], json!(true));
        assert_eq!(body["max_tokens"], json!(256));
        assert_eq!(body["temperature"], json!(0.5));
        assert_eq!(body["system"], json!("be brief\n\nstay in character"));
        assert_eq!(
            body["tools"],
            json!([{
                "name": "shell",
                "description": "run a command",
                "input_schema": { "type": "object" }
            }])
        );

        let messages = body["messages"].as_array().unwrap();
        assert_eq!(messages.len(), 3);
        assert_eq!(messages[0], json!({ "role": "user", "content": "hello" }));
        assert_eq!(
            messages[1],
            json!({
                "role": "assistant",
                "content": [
                    { "type": "text", "text": "checking" },
                    {
                        "type": "tool_use",
                        "id": "toolu_1",
                        "name": "shell",
                        "input": { "cmd": "ls" }
                    }
                ]
            })
        );
        assert_eq!(
            messages[2],
            json!({
                "role": "user",
                "content": [{
                    "type": "tool_result",
                    "tool_use_id": "toolu_1",
                    "content": "total 0",
                    "is_error": true
                }]
            })
        );
    }

    #[test]
    fn request_body_defaults_max_tokens_and_encodes_media() {
        let req = ChatRequest {
            model: "claude-sonnet-4-5".to_owned(),
            system: None,
            messages: vec![ChatMessage::new(
                Role::User,
                vec![
                    Part::Text {
                        text: "what is this".to_owned(),
                    },
                    Part::Image {
                        url: "https://example.invalid/cat.png".to_owned(),
                    },
                    Part::File {
                        name: "report.pdf".to_owned(),
                        url: "https://example.invalid/report.pdf".to_owned(),
                        mime: "application/pdf".to_owned(),
                    },
                ],
            )],
            tools: Vec::new(),
            max_output_tokens: None,
            temperature: None,
            reasoning_effort: None,
        };

        let body = build_messages_body(&req);
        assert_eq!(body["max_tokens"], json!(DEFAULT_MAX_TOKENS));
        assert!(body.get("system").is_none());
        assert!(body.get("tools").is_none());
        assert!(body.get("temperature").is_none());
        let content = &body["messages"][0]["content"];
        assert_eq!(
            content[0],
            json!({ "type": "text", "text": "what is this" })
        );
        assert_eq!(
            content[1],
            json!({
                "type": "image",
                "source": { "type": "url", "url": "https://example.invalid/cat.png" }
            })
        );
        assert_eq!(
            content[2],
            json!({
                "type": "text",
                "text": "[file: report.pdf (application/pdf)] https://example.invalid/report.pdf"
            })
        );
    }

    #[test]
    fn request_body_merges_consecutive_same_role_turns_and_parses_string_args() {
        let req = ChatRequest {
            model: "claude-sonnet-4-5".to_owned(),
            system: None,
            messages: vec![
                ChatMessage::new(
                    Role::User,
                    vec![Part::Text {
                        text: "first".to_owned(),
                    }],
                ),
                ChatMessage::new(
                    Role::User,
                    vec![Part::Text {
                        text: "second".to_owned(),
                    }],
                ),
                ChatMessage::new(
                    Role::Assistant,
                    vec![Part::ToolCall {
                        id: "toolu_1".to_owned(),
                        name: "shell".to_owned(),
                        args: json!("{\"cmd\":\"ls\"}"),
                    }],
                ),
            ],
            tools: Vec::new(),
            max_output_tokens: Some(0),
            temperature: None,
            reasoning_effort: None,
        };

        let body = build_messages_body(&req);
        assert_eq!(
            body["max_tokens"],
            json!(DEFAULT_MAX_TOKENS),
            "a zero limit falls back to the default"
        );
        let messages = body["messages"].as_array().unwrap();
        assert_eq!(messages.len(), 2);
        assert_eq!(
            messages[0],
            json!({ "role": "user", "content": "first\nsecond" })
        );
        assert_eq!(messages[1]["content"][0]["input"], json!({ "cmd": "ls" }));
    }

    #[test]
    fn base_url_is_normalised_and_debug_redacts_the_key() {
        let provider = AnthropicProvider::new("sk-test-0000", "https://gateway.invalid/");
        assert_eq!(provider.base_url(), "https://gateway.invalid");
        assert_eq!(
            provider.messages_url(),
            "https://gateway.invalid/v1/messages"
        );

        let defaulted = AnthropicProvider::new("sk-test-0000", "");
        assert_eq!(defaulted.base_url(), AnthropicProvider::DEFAULT_BASE_URL);
        assert_eq!(defaulted.name(), "anthropic");

        let rendered = format!("{provider:?}");
        assert!(rendered.contains("<redacted>"));
        assert!(!rendered.contains("sk-test-0000"));
    }

    #[test]
    fn capabilities_and_embeddings_are_reported() {
        let provider = AnthropicProvider::new("sk-test-0000", "");
        let caps = provider.capabilities("claude-sonnet-4-5");
        assert!(caps.tools && caps.vision && caps.reasoning);
        assert_eq!(
            provider.capabilities("unknown-model"),
            ModelCapabilities::conservative()
        );

        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .expect("runtime");
        let result = runtime.block_on(provider.embed(EmbedRequest {
            model: "claude-sonnet-4-5".to_owned(),
            input: vec!["hi".to_owned()],
        }));
        assert!(matches!(result, Err(ProviderError::Unsupported(_))));
    }

    #[test]
    fn attachment_parts_are_rendered_as_text_blocks() {
        let req = ChatRequest {
            model: "claude-sonnet-4-5".to_owned(),
            system: None,
            messages: vec![ChatMessage::new(
                Role::User,
                vec![Part::Attachment {
                    name: "notes.md".to_owned(),
                    mime: "text/markdown".to_owned(),
                    text: "attached body".to_owned(),
                }],
            )],
            tools: Vec::new(),
            max_output_tokens: None,
            temperature: None,
            reasoning_effort: None,
        };
        let body = build_messages_body(&req);
        assert_eq!(
            body["messages"][0]["content"],
            json!("[attachment: notes.md (text/markdown)]\nattached body")
        );
    }
}
