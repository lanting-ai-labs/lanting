//! Google Gemini (`generateContent`) adapter.
//!
//! Wire mapping (upstream SSE chunk -> [`StreamEvent`]):
//!
//! | Gemini field | StreamEvent |
//! | --- | --- |
//! | first decoded frame | [`StreamEvent::Started`] (requested model) |
//! | `candidates[0].content.parts[].text` | [`StreamEvent::TextDelta`] |
//! | `candidates[0].content.parts[].text` with `thought: true` | [`StreamEvent::ReasoningDelta`] |
//! | `candidates[0].content.parts[].functionCall{name,args}` | [`StreamEvent::ToolCallComplete`] |
//! | `usageMetadata.promptTokenCount` / `.candidatesTokenCount` | [`StreamEvent::Usage`] |
//! | `candidates[0].finishReason` | [`StreamEvent::Finished`] |
//! | `promptFeedback.blockReason` (no candidates) | [`StreamEvent::Finished`] (`blocked:<reason>`) |
//!
//! Gemini has no `[DONE]` sentinel: the stream ends when the response body
//! ends. `usageMetadata` may be repeated on every chunk with cumulative counts,
//! so the stateful decoder only reports a usage event when the counts change.
//!
//! The transport half (`stream_chat`) and the decoding half
//! ([`decode_gemini_chunk`], [`GeminiStreamDecoder`]) are separate so the
//! decoding logic is testable offline from `.sse` fixtures.

use std::collections::HashMap;
use std::fmt;

use async_trait::async_trait;
use lanting_types::{Part, Role};
use serde_json::{Map, Value, json};

use crate::capabilities::capabilities_for;
use crate::sse::SseFrame;
use crate::transport::{FrameDecoder, send_stream};
use crate::{
    ChatMessage, ChatRequest, EmbedRequest, EventStream, ModelCapabilities, ModelProvider,
    ProviderError, StreamEvent, ToolSpec,
};

/// Adapter for the Gemini `streamGenerateContent` endpoint.
pub struct GeminiProvider {
    api_key: String,
    base_url: String,
    client: reqwest::Client,
}

impl fmt::Debug for GeminiProvider {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // Never render the credential, even accidentally through `{:?}`.
        f.debug_struct("GeminiProvider")
            .field("base_url", &self.base_url)
            .field("api_key", &"<redacted>")
            .finish()
    }
}

impl GeminiProvider {
    /// Default API root, used when `base_url` is empty.
    pub const DEFAULT_BASE_URL: &'static str = "https://generativelanguage.googleapis.com";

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

    /// URL of the streaming endpoint for `model`.
    pub fn stream_url(&self, model: &str) -> String {
        format!(
            "{}/v1beta/models/{}:streamGenerateContent?alt=sse",
            self.base_url, model
        )
    }
}

fn normalize_base_url(base_url: &str) -> String {
    let trimmed = base_url.trim().trim_end_matches('/');
    if trimmed.is_empty() {
        GeminiProvider::DEFAULT_BASE_URL.to_owned()
    } else {
        trimmed.to_owned()
    }
}

/// Encodes a [`ChatRequest`] into a Gemini `generateContent` request body.
///
/// Message parts map as follows:
///
/// * `req.system` and every `Role::System` message -> `systemInstruction`;
/// * `Role::User` / `Role::Tool` -> `contents[].role = "user"`,
///   `Role::Assistant` -> `contents[].role = "model"`;
/// * `Part::Text` -> `{ "text": ... }`;
/// * `Part::Image` / `Part::File` -> `fileData` (`fileUri` + `mimeType`);
/// * `Part::Video` -> `{ "text": "[video] ..." }` (generated video links are
///   not inline media inputs for Gemini chat models);
/// * `Part::ToolCall` -> `{ "functionCall": { "name", "args" } }`;
/// * `Part::ToolResult` -> `{ "functionResponse": { "name", "response" } }`,
///   where `name` is resolved from the matching `Part::ToolCall` id (Gemini
///   addresses tool results by function name, not by call id);
/// * `Part::Reasoning` -> dropped (reasoning is never replayed upstream).
///
/// Consecutive contents with the same role are merged, because Gemini expects
/// alternating `user` / `model` turns. `generationConfig` is only emitted when
/// the caller set a limit or a temperature.
pub fn build_generate_body(req: &ChatRequest) -> Value {
    let mut system_parts: Vec<String> = Vec::new();
    if let Some(system) = req.system.as_deref().filter(|text| !text.is_empty()) {
        system_parts.push(system.to_owned());
    }

    // Gemini addresses function responses by function name; recover it from
    // the tool calls earlier in the conversation.
    let mut tool_names: HashMap<String, String> = HashMap::new();
    for message in &req.messages {
        for part in &message.parts {
            if let Part::ToolCall { id, name, .. } = part {
                tool_names.insert(id.clone(), name.clone());
            }
        }
    }

    let mut contents: Vec<(&'static str, Vec<Value>)> = Vec::new();
    for message in &req.messages {
        let role = match message.role {
            Role::Assistant => "model",
            Role::User | Role::Tool => "user",
            Role::System => {
                let text = join_text(&message.parts);
                if !text.is_empty() {
                    system_parts.push(text);
                }
                continue;
            }
        };

        let parts = encode_message(message, &tool_names);
        if parts.is_empty() {
            continue;
        }
        match contents.last_mut() {
            Some((last_role, last_parts)) if *last_role == role => last_parts.extend(parts),
            _ => contents.push((role, parts)),
        }
    }

    let contents: Vec<Value> = contents
        .into_iter()
        .map(|(role, parts)| json!({ "role": role, "parts": parts }))
        .collect();

    let mut body = Map::new();
    body.insert("contents".to_owned(), Value::Array(contents));
    if !system_parts.is_empty() {
        body.insert(
            "systemInstruction".to_owned(),
            json!({ "parts": [{ "text": system_parts.join("\n\n") }] }),
        );
    }
    if !req.tools.is_empty() {
        let declarations: Vec<Value> = req.tools.iter().map(encode_tool).collect();
        body.insert(
            "tools".to_owned(),
            json!([{ "functionDeclarations": declarations }]),
        );
    }

    let mut generation = Map::new();
    if let Some(max_tokens) = req.max_output_tokens.filter(|tokens| *tokens > 0) {
        generation.insert("maxOutputTokens".to_owned(), json!(max_tokens));
    }
    if let Some(temperature) = req.temperature {
        generation.insert("temperature".to_owned(), json!(temperature));
    }
    if let Some(effort) = req.reasoning_effort
        && capabilities_for("gemini", &req.model).reasoning
    {
        let budget = match effort {
            crate::ReasoningEffort::Minimal => 512,
            crate::ReasoningEffort::Low => 1024,
            crate::ReasoningEffort::Medium => 4096,
            crate::ReasoningEffort::High => 16384,
        };
        generation.insert(
            "thinkingConfig".to_owned(),
            json!({ "includeThoughts": true, "thinkingBudget": budget }),
        );
    }
    if !generation.is_empty() {
        body.insert("generationConfig".to_owned(), Value::Object(generation));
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

fn encode_message(message: &ChatMessage, tool_names: &HashMap<String, String>) -> Vec<Value> {
    let mut parts = Vec::new();
    for part in &message.parts {
        match part {
            Part::Text { text } => parts.push(json!({ "text": text })),
            Part::Reasoning { .. } => {}
            Part::Image { url } => parts.push(json!({
                "fileData": { "mimeType": image_mime(url), "fileUri": url },
            })),
            Part::Video { url } => parts.push(json!({
                "text": format!("[video] {url}"),
            })),
            Part::File { url, mime, .. } => parts.push(json!({
                "fileData": { "mimeType": mime, "fileUri": url },
            })),
            Part::Attachment { name, mime, text } => parts.push(json!({
                "text": format!("[attachment: {name} ({mime})]\n{text}"),
            })),
            Part::ToolCall { name, args, .. } => parts.push(json!({
                "functionCall": { "name": name, "args": function_args(args) },
            })),
            Part::ToolResult {
                id,
                content,
                is_error,
            } => {
                let name = tool_names.get(id).cloned().unwrap_or_else(|| id.clone());
                let response = if *is_error {
                    json!({ "error": content })
                } else {
                    json!({ "content": content })
                };
                parts.push(json!({
                    "functionResponse": { "name": name, "response": response },
                }));
            }
        }
    }
    parts
}

/// `Part::Image` carries no MIME type, so it is derived from the URL suffix.
fn image_mime(url: &str) -> &'static str {
    let lower = url.to_ascii_lowercase();
    if lower.ends_with(".jpg") || lower.ends_with(".jpeg") {
        "image/jpeg"
    } else if lower.ends_with(".webp") {
        "image/webp"
    } else if lower.ends_with(".gif") {
        "image/gif"
    } else {
        "image/png"
    }
}

/// Gemini requires `functionCall.args` to be an object: string arguments are
/// parsed, and anything that is not an object degrades to `{}`.
fn function_args(args: &Value) -> Value {
    match args {
        Value::Object(_) => args.clone(),
        Value::String(text) => match serde_json::from_str::<Value>(text) {
            Ok(Value::Object(map)) => Value::Object(map),
            _ => Value::Object(Map::new()),
        },
        _ => Value::Object(Map::new()),
    }
}

fn encode_tool(tool: &ToolSpec) -> Value {
    json!({
        "name": tool.name,
        "description": tool.description,
        "parameters": tool.schema,
    })
}

fn parse_frame(frame: &SseFrame) -> Result<Option<Value>, ProviderError> {
    let data = frame.data.trim();
    if data.is_empty() || data == "[DONE]" {
        return Ok(None);
    }
    let value: Value = serde_json::from_str(data)
        .map_err(|err| ProviderError::Decode(format!("invalid gemini chunk: {err}")))?;
    Ok(Some(value))
}

fn token_count(usage: &Value, field: &str) -> u32 {
    usage
        .get(field)
        .and_then(Value::as_u64)
        .unwrap_or(0)
        .min(u64::from(u32::MAX)) as u32
}

/// Decodes one Gemini SSE chunk into normalized events.
///
/// This is the pure half of the adapter: it performs no I/O and keeps no state,
/// so tool calls are numbered from `0` within the chunk. Use
/// [`GeminiStreamDecoder`] for a whole stream — it keeps the numbering running
/// across chunks and coalesces repeated `usageMetadata` blocks.
pub fn decode_gemini_chunk(frame: &SseFrame) -> Result<Vec<StreamEvent>, ProviderError> {
    match parse_frame(frame)? {
        Some(value) => {
            let mut next_tool_index = 0;
            decode_value(&value, &mut next_tool_index)
        }
        None => Ok(Vec::new()),
    }
}

fn decode_value(
    value: &Value,
    next_tool_index: &mut u32,
) -> Result<Vec<StreamEvent>, ProviderError> {
    if let Some(error) = value.get("error") {
        let message = error
            .get("message")
            .and_then(Value::as_str)
            .map(str::to_owned)
            .unwrap_or_else(|| error.to_string());
        return Err(ProviderError::Decode(format!("upstream error: {message}")));
    }

    let mut events = Vec::new();
    let mut stop_reason: Option<String> = None;

    let candidates = value
        .get("candidates")
        .and_then(Value::as_array)
        .filter(|candidates| !candidates.is_empty());

    match candidates.and_then(|candidates| candidates.first()) {
        Some(candidate) => {
            if let Some(parts) = candidate
                .pointer("/content/parts")
                .and_then(Value::as_array)
            {
                for part in parts {
                    // Gemini 2.5 thought summaries carry `"thought": true`.
                    if let Some(text) = part
                        .get("text")
                        .and_then(Value::as_str)
                        .filter(|text| !text.is_empty())
                    {
                        if part.get("thought").and_then(Value::as_bool) == Some(true) {
                            events.push(StreamEvent::ReasoningDelta {
                                text: text.to_owned(),
                            });
                        } else {
                            events.push(StreamEvent::TextDelta {
                                text: text.to_owned(),
                            });
                        }
                    }
                    if let Some(call) = part.get("functionCall") {
                        let index = *next_tool_index;
                        *next_tool_index += 1;
                        let id = call
                            .get("id")
                            .and_then(Value::as_str)
                            .filter(|id| !id.is_empty())
                            .map(str::to_owned)
                            .unwrap_or_else(|| format!("call_{index}"));
                        let name = call
                            .get("name")
                            .and_then(Value::as_str)
                            .unwrap_or_default()
                            .to_owned();
                        let args = call.get("args").cloned().unwrap_or_else(|| json!({}));
                        events.push(StreamEvent::ToolCallComplete {
                            index,
                            id,
                            name,
                            args,
                        });
                    }
                }
            }
            if let Some(reason) = candidate
                .get("finishReason")
                .and_then(Value::as_str)
                .filter(|reason| !reason.is_empty())
            {
                stop_reason = Some(reason.to_owned());
            }
        }
        None => {
            // A blocked prompt has no candidates at all; surface the block
            // reason as the stop reason so the turn still terminates cleanly.
            if let Some(reason) = value
                .pointer("/promptFeedback/blockReason")
                .and_then(Value::as_str)
                .filter(|reason| !reason.is_empty())
            {
                stop_reason = Some(format!("blocked:{reason}"));
            }
        }
    }

    if let Some(usage) = value.get("usageMetadata").filter(|usage| !usage.is_null()) {
        events.push(StreamEvent::Usage {
            input_tokens: token_count(usage, "promptTokenCount"),
            output_tokens: token_count(usage, "candidatesTokenCount"),
        });
    }

    if let Some(stop_reason) = stop_reason {
        events.push(StreamEvent::Finished { stop_reason });
    }

    Ok(events)
}

/// Stateful decoder turning a sequence of Gemini SSE chunks into one normalized
/// stream.
///
/// It emits [`StreamEvent::Started`] before the first event, numbers tool calls
/// across chunks (`call_0`, `call_1`, ... when Gemini supplies no id) and only
/// reports [`StreamEvent::Usage`] when `usageMetadata` actually changes, since
/// Gemini repeats cumulative counts on every chunk.
#[derive(Debug)]
pub struct GeminiStreamDecoder {
    model: String,
    started: bool,
    done: bool,
    tool_index: u32,
    last_usage: Option<(u32, u32)>,
}

impl GeminiStreamDecoder {
    /// Creates a decoder that reports `model` in [`StreamEvent::Started`].
    pub fn new(model: impl Into<String>) -> Self {
        Self {
            model: model.into(),
            started: false,
            done: false,
            tool_index: 0,
            last_usage: None,
        }
    }

    /// Whether a `[DONE]` sentinel was observed (Gemini itself ends the body
    /// instead; some proxies append the OpenAI sentinel).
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

        if frame.is_done() {
            self.done = true;
            return Ok(events);
        }

        let Some(value) = parse_frame(frame)? else {
            return Ok(events);
        };

        for event in decode_value(&value, &mut self.tool_index)? {
            match event {
                StreamEvent::Usage {
                    input_tokens,
                    output_tokens,
                } => {
                    let usage = (input_tokens, output_tokens);
                    if self.last_usage != Some(usage) {
                        self.last_usage = Some(usage);
                        events.push(StreamEvent::Usage {
                            input_tokens,
                            output_tokens,
                        });
                    }
                }
                other => events.push(other),
            }
        }

        Ok(events)
    }
}

impl FrameDecoder for GeminiStreamDecoder {
    fn decode(&mut self, frame: &SseFrame) -> Result<Vec<StreamEvent>, ProviderError> {
        GeminiStreamDecoder::decode(self, frame)
    }

    fn is_done(&self) -> bool {
        GeminiStreamDecoder::is_done(self)
    }
}

#[async_trait]
impl ModelProvider for GeminiProvider {
    fn name(&self) -> &'static str {
        "gemini"
    }

    fn capabilities(&self, model: &str) -> ModelCapabilities {
        capabilities_for("gemini", model)
    }

    /// Issues `POST {base_url}/v1beta/models/{model}:streamGenerateContent?alt=sse`.
    ///
    /// Cancellation works like the other adapters: the returned [`EventStream`]
    /// owns the response body, so dropping it drops the upstream connection.
    async fn stream_chat(&self, req: ChatRequest) -> Result<EventStream, ProviderError> {
        let url = self.stream_url(&req.model);
        let body = build_generate_body(&req);
        let decoder = GeminiStreamDecoder::new(req.model);
        let request = self
            .client
            .post(&url)
            .header("x-goog-api-key", &self.api_key)
            .json(&body);
        send_stream(request, decoder).await
    }

    async fn embed(&self, _req: EmbedRequest) -> Result<Vec<Vec<f32>>, ProviderError> {
        Err(ProviderError::Unsupported(
            "gemini provider does not implement embeddings".to_owned(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sse::parse_all;

    const TEXT_SSE: &[u8] = include_bytes!("../tests/fixtures/gemini_text.sse");
    const THINKING_SSE: &[u8] = include_bytes!("../tests/fixtures/gemini_thinking.sse");
    const TOOL_CALL_SSE: &[u8] = include_bytes!("../tests/fixtures/gemini_tool_call.sse");

    fn decode_fixture(bytes: &[u8], model: &str) -> Vec<StreamEvent> {
        let mut decoder = GeminiStreamDecoder::new(model);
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

    fn frame(value: Value) -> SseFrame {
        SseFrame {
            event: None,
            data: value.to_string(),
            id: None,
        }
    }

    #[test]
    fn text_stream_decodes_deltas_usage_and_finish() {
        let events = decode_fixture(TEXT_SSE, "gemini-2.5-flash");
        assert_eq!(
            events,
            vec![
                started("gemini-2.5-flash"),
                StreamEvent::TextDelta {
                    text: "Hello".to_owned(),
                },
                StreamEvent::Usage {
                    input_tokens: 9,
                    output_tokens: 1,
                },
                StreamEvent::TextDelta {
                    text: ", world".to_owned(),
                },
                StreamEvent::Usage {
                    input_tokens: 9,
                    output_tokens: 3,
                },
                StreamEvent::TextDelta {
                    text: "!".to_owned(),
                },
                StreamEvent::Usage {
                    input_tokens: 9,
                    output_tokens: 4,
                },
                StreamEvent::Finished {
                    stop_reason: "STOP".to_owned(),
                },
            ]
        );
    }

    #[test]
    fn thought_parts_map_to_reasoning() {
        let events = decode_fixture(THINKING_SSE, "gemini-2.5-flash");
        assert_eq!(
            events,
            vec![
                started("gemini-2.5-flash"),
                StreamEvent::ReasoningDelta {
                    text: "Let me think.".to_owned(),
                },
                StreamEvent::Usage {
                    input_tokens: 5,
                    output_tokens: 2,
                },
                StreamEvent::TextDelta {
                    text: "Answer".to_owned(),
                },
                StreamEvent::Usage {
                    input_tokens: 5,
                    output_tokens: 6,
                },
                StreamEvent::Finished {
                    stop_reason: "STOP".to_owned(),
                },
            ]
        );
    }

    #[test]
    fn function_call_maps_to_tool_call_complete() {
        let events = decode_fixture(TOOL_CALL_SSE, "gemini-2.5-flash");
        assert_eq!(
            events,
            vec![
                started("gemini-2.5-flash"),
                StreamEvent::ToolCallComplete {
                    index: 0,
                    id: "call_0".to_owned(),
                    name: "get_weather".to_owned(),
                    args: json!({ "city": "Paris" }),
                },
                StreamEvent::Usage {
                    input_tokens: 14,
                    output_tokens: 8,
                },
                StreamEvent::Finished {
                    stop_reason: "STOP".to_owned(),
                },
            ]
        );
    }

    #[test]
    fn repeated_usage_metadata_is_coalesced() {
        let usage = json!({
            "candidates": [{
                "content": { "parts": [{ "text": "chunk" }], "role": "model" },
                "index": 0
            }],
            "usageMetadata": { "promptTokenCount": 7, "candidatesTokenCount": 2 }
        });
        let mut decoder = GeminiStreamDecoder::new("gemini-2.5-flash");
        let first = decoder.decode(&frame(usage.clone())).unwrap();
        let second = decoder.decode(&frame(usage)).unwrap();

        assert_eq!(
            first,
            vec![
                started("gemini-2.5-flash"),
                StreamEvent::TextDelta {
                    text: "chunk".to_owned(),
                },
                StreamEvent::Usage {
                    input_tokens: 7,
                    output_tokens: 2,
                },
            ]
        );
        assert_eq!(
            second,
            vec![StreamEvent::TextDelta {
                text: "chunk".to_owned(),
            }],
            "identical cumulative usage is not reported twice"
        );
    }

    #[test]
    fn tool_call_indices_increment_across_chunks() {
        let mut decoder = GeminiStreamDecoder::new("gemini-2.5-flash");
        let first = decoder
            .decode(&frame(json!({
                "candidates": [{
                    "content": { "parts": [{ "functionCall": { "name": "a", "args": {} } }] },
                    "index": 0
                }]
            })))
            .unwrap();
        let second = decoder
            .decode(&frame(json!({
                "candidates": [{
                    "content": { "parts": [{ "functionCall": { "name": "b", "args": {} } }] },
                    "index": 0
                }]
            })))
            .unwrap();

        assert_eq!(
            first,
            vec![
                started("gemini-2.5-flash"),
                StreamEvent::ToolCallComplete {
                    index: 0,
                    id: "call_0".to_owned(),
                    name: "a".to_owned(),
                    args: json!({}),
                },
            ]
        );
        assert_eq!(
            second,
            vec![StreamEvent::ToolCallComplete {
                index: 1,
                id: "call_1".to_owned(),
                name: "b".to_owned(),
                args: json!({}),
            }]
        );
    }

    #[test]
    fn upstream_function_call_id_is_preserved() {
        let events = decode_gemini_chunk(&frame(json!({
            "candidates": [{
                "content": { "parts": [{ "functionCall": { "id": "fc_1", "name": "a", "args": {} } }] },
                "index": 0
            }]
        })))
        .unwrap();
        assert_eq!(
            events,
            vec![StreamEvent::ToolCallComplete {
                index: 0,
                id: "fc_1".to_owned(),
                name: "a".to_owned(),
                args: json!({}),
            }]
        );
    }

    #[test]
    fn blocked_prompt_finishes_with_the_block_reason() {
        let events = decode_gemini_chunk(&frame(json!({
            "promptFeedback": { "blockReason": "SAFETY" }
        })))
        .unwrap();
        assert_eq!(
            events,
            vec![StreamEvent::Finished {
                stop_reason: "blocked:SAFETY".to_owned(),
            }]
        );
    }

    #[test]
    fn chunked_byte_feed_matches_single_shot_decode() {
        let expected = decode_fixture(TEXT_SSE, "gemini-2.5-flash");

        let mut parser = crate::sse::SseParser::new();
        let mut decoder = GeminiStreamDecoder::new("gemini-2.5-flash");
        let mut events = Vec::new();
        for chunk in TEXT_SSE.chunks(5) {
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
    fn error_payload_and_invalid_json_are_decode_errors() {
        let error = frame(json!({
            "error": { "code": 400, "message": "API key not valid", "status": "INVALID_ARGUMENT" }
        }));
        match decode_gemini_chunk(&error) {
            Err(ProviderError::Decode(message)) => {
                assert!(message.contains("API key not valid"), "{message}");
            }
            other => panic!("expected decode error, got {other:?}"),
        }

        let broken = SseFrame {
            event: None,
            data: "{not json".to_owned(),
            id: None,
        };
        match decode_gemini_chunk(&broken) {
            Err(ProviderError::Decode(message)) => {
                assert!(message.contains("invalid gemini chunk"), "{message}");
            }
            other => panic!("expected decode error, got {other:?}"),
        }
    }

    #[test]
    fn empty_and_done_frames_yield_no_events() {
        assert!(
            decode_gemini_chunk(&SseFrame::default())
                .unwrap()
                .is_empty()
        );

        let done = SseFrame {
            event: None,
            data: "[DONE]".to_owned(),
            id: None,
        };
        let mut decoder = GeminiStreamDecoder::new("gemini-2.5-flash");
        let events = decoder.decode(&done).unwrap();
        assert!(decoder.is_done());
        assert_eq!(events, vec![started("gemini-2.5-flash")]);
    }

    #[test]
    fn request_body_maps_system_contents_tools_and_function_responses() {
        let req = ChatRequest {
            model: "gemini-2.5-flash".to_owned(),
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
                            id: "call_1".to_owned(),
                            name: "shell".to_owned(),
                            args: json!({ "cmd": "ls" }),
                        },
                    ],
                ),
                ChatMessage::new(
                    Role::Tool,
                    vec![Part::ToolResult {
                        id: "call_1".to_owned(),
                        content: "total 0".to_owned(),
                        is_error: false,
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

        let body = build_generate_body(&req);
        assert_eq!(
            body["systemInstruction"],
            json!({ "parts": [{ "text": "be brief\n\nstay in character" }] })
        );
        assert_eq!(
            body["tools"],
            json!([{
                "functionDeclarations": [{
                    "name": "shell",
                    "description": "run a command",
                    "parameters": { "type": "object" }
                }]
            }])
        );
        assert_eq!(
            body["generationConfig"],
            json!({ "maxOutputTokens": 256, "temperature": 0.5 })
        );

        let contents = body["contents"].as_array().unwrap();
        assert_eq!(contents.len(), 3);
        assert_eq!(
            contents[0],
            json!({ "role": "user", "parts": [{ "text": "hello" }] })
        );
        assert_eq!(
            contents[1],
            json!({
                "role": "model",
                "parts": [
                    { "text": "checking" },
                    { "functionCall": { "name": "shell", "args": { "cmd": "ls" } } }
                ]
            })
        );
        assert_eq!(
            contents[2],
            json!({
                "role": "user",
                "parts": [{
                    "functionResponse": {
                        "name": "shell",
                        "response": { "content": "total 0" }
                    }
                }]
            })
        );
    }

    #[test]
    fn reasoning_effort_sets_thinking_config_for_reasoning_models() {
        let req = ChatRequest {
            model: "gemini-2.5-pro".to_owned(),
            system: None,
            messages: vec![ChatMessage::new(
                Role::User,
                vec![Part::Text {
                    text: "think".to_owned(),
                }],
            )],
            tools: Vec::new(),
            max_output_tokens: None,
            temperature: None,
            reasoning_effort: Some(crate::ReasoningEffort::Medium),
        };
        let body = build_generate_body(&req);
        assert_eq!(
            body["generationConfig"]["thinkingConfig"],
            json!({ "includeThoughts": true, "thinkingBudget": 4096 })
        );

        let non_reasoning = ChatRequest {
            model: "gemini-2.0-flash".to_owned(),
            ..req
        };
        assert!(
            build_generate_body(&non_reasoning)
                .pointer("/generationConfig/thinkingConfig")
                .is_none()
        );
    }

    #[test]
    fn request_body_encodes_media_and_omits_empty_generation_config() {
        let req = ChatRequest {
            model: "gemini-2.5-flash".to_owned(),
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

        let body = build_generate_body(&req);
        assert!(body.get("systemInstruction").is_none());
        assert!(body.get("tools").is_none());
        assert!(body.get("generationConfig").is_none());
        let parts = body["contents"][0]["parts"].as_array().unwrap();
        assert_eq!(parts[0], json!({ "text": "what is this" }));
        assert_eq!(
            parts[1],
            json!({
                "fileData": {
                    "mimeType": "image/png",
                    "fileUri": "https://example.invalid/cat.png"
                }
            })
        );
        assert_eq!(
            parts[2],
            json!({
                "fileData": {
                    "mimeType": "application/pdf",
                    "fileUri": "https://example.invalid/report.pdf"
                }
            })
        );
    }

    #[test]
    fn request_body_merges_consecutive_turns_and_marks_errors() {
        let req = ChatRequest {
            model: "gemini-2.5-flash".to_owned(),
            system: None,
            messages: vec![
                ChatMessage::new(
                    Role::User,
                    vec![Part::Text {
                        text: "first".to_owned(),
                    }],
                ),
                ChatMessage::new(
                    Role::Tool,
                    vec![Part::ToolResult {
                        id: "call_9".to_owned(),
                        content: "boom".to_owned(),
                        is_error: true,
                    }],
                ),
            ],
            tools: Vec::new(),
            max_output_tokens: Some(0),
            temperature: None,
            reasoning_effort: None,
        };

        let body = build_generate_body(&req);
        assert!(body.get("generationConfig").is_none());
        let contents = body["contents"].as_array().unwrap();
        assert_eq!(contents.len(), 1, "consecutive user turns are merged");
        assert_eq!(
            contents[0]["parts"][1],
            json!({
                "functionResponse": {
                    "name": "call_9",
                    "response": { "error": "boom" }
                }
            }),
            "an unknown tool call id falls back to the id as the function name"
        );
    }

    #[test]
    fn endpoint_url_is_built_and_debug_redacts_the_key() {
        let provider = GeminiProvider::new("test-key", "https://gateway.invalid/");
        assert_eq!(provider.base_url(), "https://gateway.invalid");
        assert_eq!(
            provider.stream_url("gemini-2.5-flash"),
            "https://gateway.invalid/v1beta/models/gemini-2.5-flash:streamGenerateContent?alt=sse"
        );

        let defaulted = GeminiProvider::new("test-key", "");
        assert_eq!(defaulted.base_url(), GeminiProvider::DEFAULT_BASE_URL);
        assert_eq!(defaulted.name(), "gemini");

        let rendered = format!("{provider:?}");
        assert!(rendered.contains("<redacted>"));
        assert!(!rendered.contains("test-key"));
    }

    #[test]
    fn capabilities_and_embeddings_are_reported() {
        let provider = GeminiProvider::new("test-key", "");
        let caps = provider.capabilities("gemini-2.5-pro");
        assert!(caps.tools && caps.vision && caps.reasoning);
        assert_eq!(
            provider.capabilities("unknown-model"),
            ModelCapabilities::conservative()
        );

        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .expect("runtime");
        let result = runtime.block_on(provider.embed(EmbedRequest {
            model: "text-embedding-004".to_owned(),
            input: vec!["hi".to_owned()],
        }));
        assert!(matches!(result, Err(ProviderError::Unsupported(_))));
    }

    #[test]
    fn attachment_parts_are_rendered_as_text_parts() {
        let req = ChatRequest {
            model: "gemini-2.5-pro".to_owned(),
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
        let body = build_generate_body(&req);
        assert_eq!(
            body["contents"][0]["parts"][0]["text"],
            json!("[attachment: notes.md (text/markdown)]\nattached body")
        );
    }
}
