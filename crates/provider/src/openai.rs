//! OpenAI (and OpenAI compatible gateway) adapter.
//!
//! Wire mapping (upstream SSE chunk -> [`StreamEvent`]):
//!
//! | OpenAI field                                    | StreamEvent |
//! |-------------------------------------------------|-------------|
//! | first decoded frame                             | [`StreamEvent::Started`] (requested model) |
//! | `choices[0].delta.content`                      | [`StreamEvent::TextDelta`] |
//! | `choices[0].delta.reasoning_content` / `.reasoning` | [`StreamEvent::ReasoningDelta`] |
//! | `choices[0].delta.tool_calls[i]`                | [`StreamEvent::ToolCallDelta`] (accumulated per `index`) |
//! | accumulated tool call at finish                 | [`StreamEvent::ToolCallComplete`] |
//! | `usage.prompt_tokens` / `usage.completion_tokens` | [`StreamEvent::Usage`] |
//! | `choices[0].finish_reason`                      | [`StreamEvent::Finished`] |
//! | `data: [DONE]`                                  | end of stream (pending tool calls flushed) |
//!
//! The transport half (`stream_chat`) and the decoding half
//! ([`decode_openai_chunk`], [`OpenAiStreamDecoder`]) are separate so the
//! decoding logic is testable offline from `.sse` fixtures.

use std::collections::BTreeMap;
use std::fmt;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use async_trait::async_trait;
use lanting_types::{Part, Role};
use serde_json::{Map, Value, json};

use crate::sse::SseFrame;
use crate::transport::{FrameDecoder, send_stream, truncate_body};
use crate::{
    ChatMessage, ChatRequest, EditImageRequest, EmbedRequest, EventStream, GeneratedImage,
    GeneratedVideo, ImageEditInput, ImageRequest, ImageResponse, ModelCapabilities, ModelProvider,
    ProviderError, RemixVideoRequest, SpeechRequest, SpeechResponse, StreamEvent, ToolSpec,
    TranscriptionRequest, VideoRequest, VideoResponse,
};

/// Largest generated video accepted from an upstream provider (25 MiB).
pub const MAX_VIDEO_BYTES: usize = 25 * 1024 * 1024;

/// Largest synthesized speech clip accepted from an upstream provider (10 MiB).
pub const MAX_SPEECH_BYTES: usize = 10 * 1024 * 1024;

/// Largest audio upload accepted for transcription (25 MiB).
pub const MAX_AUDIO_BYTES: usize = 25 * 1024 * 1024;

/// Largest single image accepted for an edit request (25 MiB).
pub const MAX_IMAGE_EDIT_BYTES: usize = 25 * 1024 * 1024;

static AUDIO_BOUNDARY: AtomicU64 = AtomicU64::new(0);
static IMAGE_EDIT_BOUNDARY: AtomicU64 = AtomicU64::new(0);

/// Delay between `/videos/{id}` status polls.
const VIDEO_POLL_INTERVAL: Duration = Duration::from_secs(3);

/// Upper bound on how long a single video job may run before it is abandoned.
const VIDEO_POLL_TIMEOUT: Duration = Duration::from_secs(600);

/// Adapter for OpenAI and any OpenAI compatible gateway.
pub struct OpenAiProvider {
    api_key: String,
    base_url: String,
    client: reqwest::Client,
}

impl fmt::Debug for OpenAiProvider {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // Never render the credential, even accidentally through `{:?}`.
        f.debug_struct("OpenAiProvider")
            .field("base_url", &self.base_url)
            .field("api_key", &"<redacted>")
            .finish()
    }
}

impl OpenAiProvider {
    /// Default endpoint, used when `base_url` is empty.
    pub const DEFAULT_BASE_URL: &'static str = "https://api.openai.com/v1";

    /// Builds a provider for `base_url` (for example `https://api.openai.com/v1`
    /// or any compatible gateway). An empty `base_url` falls back to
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

    pub(crate) fn endpoint(&self, path: &str) -> String {
        format!("{}/{}", self.base_url, path.trim_start_matches('/'))
    }

    /// Sends a streaming request to `url` with a caller supplied body and
    /// decoder.
    ///
    /// This is the extension point for [`crate::openai_compat`], which adjusts
    /// the request body and the event mapping without duplicating the transport.
    pub(crate) async fn stream_with<D>(
        &self,
        url: &str,
        body: &Value,
        decoder: D,
    ) -> Result<EventStream, ProviderError>
    where
        D: FrameDecoder + 'static,
    {
        let request = self.client.post(url).bearer_auth(&self.api_key).json(body);
        send_stream(request, decoder).await
    }

    async fn submit_video_job(&self, path: &str, body: &Value) -> Result<VideoJob, ProviderError> {
        let response = self
            .client
            .post(self.endpoint(path))
            .bearer_auth(&self.api_key)
            .json(body)
            .send()
            .await
            .map_err(|err| ProviderError::Transport(err.to_string()))?;
        let status = response.status();
        if !status.is_success() {
            let body = response.text().await.unwrap_or_default();
            return Err(ProviderError::Http {
                status: status.as_u16(),
                body: truncate_body(&body),
            });
        }
        let text = response
            .text()
            .await
            .map_err(|err| ProviderError::Transport(err.to_string()))?;
        parse_video_job(&text)
    }

    async fn wait_for_video(&self, mut job: VideoJob) -> Result<VideoJob, ProviderError> {
        let poll_url = self.endpoint(&format!("videos/{}", job.id));
        let deadline = tokio::time::Instant::now() + VIDEO_POLL_TIMEOUT;
        loop {
            match job.status {
                VideoJobStatus::Completed => return Ok(job),
                VideoJobStatus::Failed => {
                    return Err(ProviderError::Transport(format!(
                        "video generation failed: {}",
                        job.error
                            .unwrap_or_else(|| "upstream reported failure".to_owned())
                    )));
                }
                VideoJobStatus::Queued | VideoJobStatus::InProgress => {}
            }
            if tokio::time::Instant::now() >= deadline {
                return Err(ProviderError::Transport(
                    "video generation timed out".to_owned(),
                ));
            }
            tokio::time::sleep(VIDEO_POLL_INTERVAL).await;
            let response = self
                .client
                .get(&poll_url)
                .bearer_auth(&self.api_key)
                .send()
                .await
                .map_err(|err| ProviderError::Transport(err.to_string()))?;
            let status = response.status();
            if !status.is_success() {
                let body = response.text().await.unwrap_or_default();
                return Err(ProviderError::Http {
                    status: status.as_u16(),
                    body: truncate_body(&body),
                });
            }
            let text = response
                .text()
                .await
                .map_err(|err| ProviderError::Transport(err.to_string()))?;
            job = parse_video_job(&text)?;
        }
    }

    async fn download_video(&self, job_id: &str) -> Result<VideoResponse, ProviderError> {
        let response = self
            .client
            .get(self.endpoint(&format!("videos/{job_id}/content")))
            .bearer_auth(&self.api_key)
            .send()
            .await
            .map_err(|err| ProviderError::Transport(err.to_string()))?;
        let status = response.status();
        if !status.is_success() {
            let body = response.text().await.unwrap_or_default();
            return Err(ProviderError::Http {
                status: status.as_u16(),
                body: truncate_body(&body),
            });
        }
        if response
            .content_length()
            .is_some_and(|len| len > MAX_VIDEO_BYTES as u64)
        {
            return Err(ProviderError::Decode(format!(
                "generated video exceeds the {MAX_VIDEO_BYTES} byte limit"
            )));
        }
        let mime = response
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|value| value.to_str().ok())
            .filter(|value| value.starts_with("video/"))
            .unwrap_or("video/mp4")
            .to_owned();
        let bytes = response
            .bytes()
            .await
            .map_err(|err| ProviderError::Transport(err.to_string()))?;
        if bytes.is_empty() {
            return Err(ProviderError::Decode(
                "video response contained no content".to_owned(),
            ));
        }
        if bytes.len() > MAX_VIDEO_BYTES {
            return Err(ProviderError::Decode(format!(
                "generated video exceeds the {MAX_VIDEO_BYTES} byte limit"
            )));
        }
        Ok(VideoResponse {
            videos: vec![GeneratedVideo {
                bytes: bytes.to_vec(),
                mime,
                provider_id: Some(job_id.to_owned()),
            }],
        })
    }
}

fn normalize_base_url(base_url: &str) -> String {
    let trimmed = base_url.trim().trim_end_matches('/');
    if trimmed.is_empty() {
        OpenAiProvider::DEFAULT_BASE_URL.to_owned()
    } else {
        trimmed.to_owned()
    }
}

/// Capability presets for well known OpenAI model families.
///
/// This is the OpenAI entry point of the capability matrix; the values live in
/// [`crate::capabilities::capabilities_for`]. Unknown models fall back to
/// [`ModelCapabilities::conservative`] so the runtime never assumes a feature
/// the gateway may reject.
pub fn openai_capabilities(model: &str) -> ModelCapabilities {
    crate::capabilities::capabilities_for("openai", model)
}

/// Encodes a [`ChatRequest`] into an OpenAI chat completion request body.
///
/// Message parts map as follows:
///
/// * `Part::Text` -> message `content`;
/// * `Part::Image` -> `content` block of type `image_url`;
/// * `Part::Video` -> `content` text block carrying the video URL;
/// * `Part::File` -> `content` text block carrying the name, MIME type and URL;
/// * `Part::ToolCall` -> assistant `tool_calls[]` entry;
/// * `Part::ToolResult` -> a separate `role: "tool"` message with `tool_call_id`;
/// * `Part::Reasoning` -> dropped (reasoning is never replayed upstream).
pub fn build_chat_body(req: &ChatRequest) -> Value {
    let mut messages: Vec<Value> = Vec::new();

    if let Some(system) = req.system.as_deref().filter(|s| !s.is_empty()) {
        messages.push(json!({ "role": "system", "content": system }));
    }
    for message in &req.messages {
        messages.extend(encode_message(message));
    }

    let mut body = Map::new();
    body.insert("model".to_owned(), json!(req.model));
    body.insert("messages".to_owned(), Value::Array(messages));
    body.insert("stream".to_owned(), json!(true));
    // Ask for a trailing usage chunk; gateways that ignore it simply omit it.
    body.insert(
        "stream_options".to_owned(),
        json!({ "include_usage": true }),
    );
    if let Some(max_tokens) = req.max_output_tokens {
        body.insert("max_tokens".to_owned(), json!(max_tokens));
    }
    if let Some(temperature) = req.temperature {
        body.insert("temperature".to_owned(), json!(temperature));
    }
    if let Some(effort) = req.reasoning_effort
        && openai_capabilities(&req.model).reasoning
    {
        body.insert("reasoning_effort".to_owned(), json!(effort.as_str()));
    }
    if !req.tools.is_empty() {
        let tools: Vec<Value> = req.tools.iter().map(encode_tool).collect();
        body.insert("tools".to_owned(), Value::Array(tools));
    }
    Value::Object(body)
}

fn role_name(role: Role) -> &'static str {
    match role {
        Role::System => "system",
        Role::User => "user",
        Role::Assistant => "assistant",
        Role::Tool => "tool",
    }
}

fn encode_tool(tool: &ToolSpec) -> Value {
    json!({
        "type": "function",
        "function": {
            "name": tool.name,
            "description": tool.description,
            "parameters": tool.schema,
        }
    })
}

/// Tool arguments travel as a JSON *string* on the wire.
fn args_to_wire(args: &Value) -> String {
    match args {
        // Already serialized (or a bare string argument).
        Value::String(text) => text.clone(),
        other => other.to_string(),
    }
}

fn encode_message(message: &ChatMessage) -> Vec<Value> {
    let role = role_name(message.role);
    let mut texts: Vec<String> = Vec::new();
    let mut blocks: Vec<Value> = Vec::new();
    let mut tool_calls: Vec<Value> = Vec::new();
    let mut tool_results: Vec<Value> = Vec::new();
    let mut has_media = false;

    for part in &message.parts {
        match part {
            Part::Text { text } => {
                texts.push(text.clone());
                blocks.push(json!({ "type": "text", "text": text }));
            }
            Part::Reasoning { .. } => {}
            Part::ToolCall { id, name, args } => {
                tool_calls.push(json!({
                    "id": id,
                    "type": "function",
                    "function": { "name": name, "arguments": args_to_wire(args) },
                }));
            }
            Part::ToolResult { id, content, .. } => {
                tool_results.push(json!({
                    "role": "tool",
                    "tool_call_id": id,
                    "content": content,
                }));
            }
            Part::Image { url } => {
                has_media = true;
                blocks.push(json!({ "type": "image_url", "image_url": { "url": url } }));
            }
            Part::Video { url } => {
                has_media = true;
                blocks.push(json!({
                    "type": "text",
                    "text": format!("[video] {url}"),
                }));
            }
            Part::File { name, url, mime } => {
                has_media = true;
                blocks.push(json!({
                    "type": "text",
                    "text": format!("[file: {name} ({mime})] {url}"),
                }));
            }
            Part::Attachment { name, mime, text } => {
                let rendered = format!("[attachment: {name} ({mime})]\n{text}");
                texts.push(rendered.clone());
                blocks.push(json!({ "type": "text", "text": rendered }));
            }
        }
    }

    let content = if has_media {
        Value::Array(blocks)
    } else {
        Value::String(texts.join("\n"))
    };

    let mut out = Vec::new();
    if !tool_calls.is_empty() {
        out.push(json!({
            "role": role,
            "content": content,
            "tool_calls": tool_calls,
        }));
    } else if has_media || !texts.is_empty() {
        out.push(json!({ "role": role, "content": content }));
    }
    // `role: "tool"` messages always follow the assistant tool call message.
    out.extend(tool_results);
    out
}

/// Decodes a single SSE frame into normalized events.
///
/// This is the pure half of the adapter: it performs no I/O and only looks at
/// `frame.data`. Tool call fragments are reported as [`StreamEvent::ToolCallDelta`];
/// accumulation into [`StreamEvent::ToolCallComplete`] is
/// [`OpenAiStreamDecoder`]'s job. A `[DONE]` or empty frame yields no events.
pub fn decode_openai_chunk(frame: &SseFrame) -> Result<Vec<StreamEvent>, ProviderError> {
    let data = frame.data.trim();
    if data.is_empty() || data == "[DONE]" {
        return Ok(Vec::new());
    }

    let value: Value = serde_json::from_str(data)
        .map_err(|err| ProviderError::Decode(format!("invalid openai chunk: {err}")))?;

    if let Some(error) = value.get("error") {
        let message = error
            .get("message")
            .and_then(Value::as_str)
            .map(str::to_owned)
            .unwrap_or_else(|| error.to_string());
        return Err(ProviderError::Decode(format!("upstream error: {message}")));
    }

    let mut events = Vec::new();

    if let Some(choice) = value
        .get("choices")
        .and_then(Value::as_array)
        .and_then(|choices| choices.first())
    {
        if let Some(delta) = choice.get("delta") {
            if let Some(reasoning) = delta
                .get("reasoning_content")
                .or_else(|| delta.get("reasoning"))
                .and_then(Value::as_str)
                .filter(|text| !text.is_empty())
            {
                events.push(StreamEvent::ReasoningDelta {
                    text: reasoning.to_owned(),
                });
            }
            if let Some(content) = delta
                .get("content")
                .and_then(Value::as_str)
                .filter(|text| !text.is_empty())
            {
                events.push(StreamEvent::TextDelta {
                    text: content.to_owned(),
                });
            }
            if let Some(tool_calls) = delta.get("tool_calls").and_then(Value::as_array) {
                for (position, call) in tool_calls.iter().enumerate() {
                    let index = call
                        .get("index")
                        .and_then(Value::as_u64)
                        .unwrap_or(position as u64)
                        .min(u64::from(u32::MAX)) as u32;
                    let id = call
                        .get("id")
                        .and_then(Value::as_str)
                        .filter(|id| !id.is_empty())
                        .map(str::to_owned);
                    let function = call.get("function");
                    let name = function
                        .and_then(|f| f.get("name"))
                        .and_then(Value::as_str)
                        .filter(|name| !name.is_empty())
                        .map(str::to_owned);
                    let args_delta = function
                        .and_then(|f| f.get("arguments"))
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_owned();
                    events.push(StreamEvent::ToolCallDelta {
                        index,
                        id,
                        name,
                        args_delta,
                    });
                }
            }
        }
        if let Some(stop_reason) = choice
            .get("finish_reason")
            .and_then(Value::as_str)
            .filter(|reason| !reason.is_empty())
        {
            events.push(StreamEvent::Finished {
                stop_reason: stop_reason.to_owned(),
            });
        }
    }

    // Usage normally arrives in its own chunk after the finish chunk.
    if let Some(usage) = value.get("usage").filter(|usage| !usage.is_null()) {
        let input_tokens = usage
            .get("prompt_tokens")
            .or_else(|| usage.get("input_tokens"))
            .and_then(Value::as_u64)
            .unwrap_or(0);
        let output_tokens = usage
            .get("completion_tokens")
            .or_else(|| usage.get("output_tokens"))
            .and_then(Value::as_u64)
            .unwrap_or(0);
        events.push(StreamEvent::Usage {
            input_tokens: input_tokens.min(u64::from(u32::MAX)) as u32,
            output_tokens: output_tokens.min(u64::from(u32::MAX)) as u32,
        });
    }

    Ok(events)
}

#[derive(Debug, Default)]
struct PendingToolCall {
    id: Option<String>,
    name: Option<String>,
    args: String,
}

/// Stateful decoder turning a sequence of SSE frames into one normalized stream.
///
/// It emits [`StreamEvent::Started`] before the first event, accumulates
/// `delta.tool_calls` fragments per `index` and flushes them as
/// [`StreamEvent::ToolCallComplete`] when the turn finishes (or on `[DONE]`).
#[derive(Debug)]
pub struct OpenAiStreamDecoder {
    model: String,
    started: bool,
    done: bool,
    tools: BTreeMap<u32, PendingToolCall>,
}

impl OpenAiStreamDecoder {
    /// Creates a decoder that reports `model` in [`StreamEvent::Started`].
    pub fn new(model: impl Into<String>) -> Self {
        Self {
            model: model.into(),
            started: false,
            done: false,
            tools: BTreeMap::new(),
        }
    }

    /// Whether the `[DONE]` sentinel has been observed.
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
            events.extend(self.flush_tools());
            return Ok(events);
        }

        for event in decode_openai_chunk(frame)? {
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
                StreamEvent::Finished { stop_reason } => {
                    // Tool calls are complete before the turn is reported done.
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
            .map(|(index, call)| StreamEvent::ToolCallComplete {
                index,
                id: call.id.unwrap_or_else(|| format!("call_{index}")),
                name: call.name.unwrap_or_default(),
                args: parse_tool_args(&call.args),
            })
            .collect()
    }
}

impl FrameDecoder for OpenAiStreamDecoder {
    fn decode(&mut self, frame: &SseFrame) -> Result<Vec<StreamEvent>, ProviderError> {
        OpenAiStreamDecoder::decode(self, frame)
    }

    fn is_done(&self) -> bool {
        OpenAiStreamDecoder::is_done(self)
    }
}

/// Parses accumulated tool arguments; invalid JSON is preserved as a string so
/// the runtime can report it instead of losing the payload.
pub(crate) fn parse_tool_args(raw: &str) -> Value {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Value::Object(Map::new());
    }
    serde_json::from_str(trimmed).unwrap_or_else(|_| Value::String(raw.to_owned()))
}

/// Decodes an `/images/generations` response into normalized image records.
pub fn parse_image_response(body: &str) -> Result<ImageResponse, ProviderError> {
    let value: Value = serde_json::from_str(body)
        .map_err(|err| ProviderError::Decode(format!("invalid image response: {err}")))?;
    let data = value
        .get("data")
        .and_then(Value::as_array)
        .ok_or_else(|| ProviderError::Decode("image response has no `data` array".to_owned()))?;
    let mut images = Vec::with_capacity(data.len());
    let mut revised_prompt = None;
    for item in data {
        let url = item
            .get("url")
            .and_then(Value::as_str)
            .filter(|value| !value.is_empty())
            .map(str::to_owned);
        let b64_json = item
            .get("b64_json")
            .and_then(Value::as_str)
            .filter(|value| !value.is_empty())
            .map(str::to_owned);
        if url.is_none() && b64_json.is_none() {
            continue;
        }
        if revised_prompt.is_none() {
            revised_prompt = item
                .get("revised_prompt")
                .and_then(Value::as_str)
                .filter(|value| !value.is_empty())
                .map(str::to_owned);
        }
        images.push(GeneratedImage { url, b64_json });
    }
    if images.is_empty() {
        return Err(ProviderError::Decode(
            "image response contained no usable images".to_owned(),
        ));
    }
    Ok(ImageResponse {
        images,
        revised_prompt,
    })
}

/// Lifecycle of an upstream video generation job.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VideoJobStatus {
    /// Accepted but not started.
    Queued,
    /// Rendering in progress.
    InProgress,
    /// Finished; the content endpoint can be downloaded.
    Completed,
    /// Failed or cancelled upstream.
    Failed,
}

/// Decoded `/videos` job object.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VideoJob {
    /// Upstream job identifier.
    pub id: String,
    /// Current lifecycle state.
    pub status: VideoJobStatus,
    /// Upstream failure detail, when reported.
    pub error: Option<String>,
}

/// Decodes an OpenAI `/videos` job object.
pub fn parse_video_job(body: &str) -> Result<VideoJob, ProviderError> {
    let value: Value = serde_json::from_str(body)
        .map_err(|err| ProviderError::Decode(format!("invalid video job response: {err}")))?;
    let id = value
        .get("id")
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| ProviderError::Decode("video job has no `id`".to_owned()))?;
    let raw_status = value
        .get("status")
        .and_then(Value::as_str)
        .ok_or_else(|| ProviderError::Decode("video job has no `status`".to_owned()))?;
    let status = match raw_status {
        "queued" => VideoJobStatus::Queued,
        "in_progress" | "processing" => VideoJobStatus::InProgress,
        "completed" | "succeeded" => VideoJobStatus::Completed,
        "failed" | "cancelled" | "canceled" => VideoJobStatus::Failed,
        other => {
            return Err(ProviderError::Decode(format!(
                "unknown video job status `{other}`"
            )));
        }
    };
    let error = value
        .get("error")
        .and_then(|error| {
            error
                .get("message")
                .and_then(Value::as_str)
                .or_else(|| error.as_str())
        })
        .map(str::to_owned);
    Ok(VideoJob {
        id: id.to_owned(),
        status,
        error,
    })
}

/// Maps an OpenAI `response_format` to the MIME type sent to clients.
pub fn speech_mime(format: &str) -> &'static str {
    match format.trim().to_ascii_lowercase().as_str() {
        "wav" => "audio/wav",
        "opus" => "audio/ogg",
        "aac" => "audio/aac",
        "flac" => "audio/flac",
        "pcm" => "audio/pcm",
        _ => "audio/mpeg",
    }
}

/// Encodes a [`SpeechRequest`] into an OpenAI `/audio/speech` request body.
pub fn build_speech_body(req: &SpeechRequest) -> Value {
    json!({
        "model": req.model,
        "input": req.input,
        "voice": req.voice,
        "response_format": req.format.trim().to_ascii_lowercase(),
    })
}

/// Encodes a [`RemixVideoRequest`] into an OpenAI `/videos/{id}/remix` body.
pub fn build_remix_video_body(req: &RemixVideoRequest) -> Value {
    json!({ "prompt": req.prompt })
}

/// Builds a multipart `/images/edits` request body.
pub fn build_image_edit_body(boundary: &str, req: &EditImageRequest) -> Vec<u8> {
    let mut body = Vec::new();
    push_text_part(&mut body, boundary, "model", &req.model);
    push_text_part(&mut body, boundary, "prompt", &req.prompt);
    push_text_part(&mut body, boundary, "n", &req.count.clamp(1, 4).to_string());
    if let Some(size) = req.size.as_deref().filter(|value| !value.trim().is_empty()) {
        push_text_part(&mut body, boundary, "size", size);
    }
    if let Some(quality) = req
        .quality
        .as_deref()
        .filter(|value| !value.trim().is_empty())
    {
        push_text_part(&mut body, boundary, "quality", quality);
    }
    let image_field = if req.images.len() == 1 {
        "image"
    } else {
        "image[]"
    };
    for image in &req.images {
        push_file_part(&mut body, boundary, image_field, image);
    }
    if let Some(mask) = &req.mask {
        push_file_part(&mut body, boundary, "mask", mask);
    }
    body.extend_from_slice(format!("--{boundary}--\r\n").as_bytes());
    body
}

fn push_text_part(body: &mut Vec<u8>, boundary: &str, name: &str, value: &str) {
    body.extend_from_slice(
        format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"{name}\"\r\n\r\n{value}\r\n"
        )
        .as_bytes(),
    );
}

fn push_file_part(body: &mut Vec<u8>, boundary: &str, name: &str, image: &ImageEditInput) {
    let filename = image.filename.replace(['"', '\r', '\n'], "_");
    let mime = image.mime.replace(['\r', '\n'], "");
    body.extend_from_slice(
        format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"{name}\"; filename=\"{filename}\"\r\nContent-Type: {mime}\r\n\r\n"
        )
        .as_bytes(),
    );
    body.extend_from_slice(&image.bytes);
    body.extend_from_slice(b"\r\n");
}

/// Builds a multipart `/audio/transcriptions` request body.
pub fn build_transcription_body(boundary: &str, req: &TranscriptionRequest) -> Vec<u8> {
    let filename = req.filename.replace(['"', '\r', '\n'], "_");
    let mime = req.mime.replace(['\r', '\n'], "");
    let mut body = Vec::with_capacity(req.bytes.len() + 512);
    body.extend_from_slice(
        format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"model\"\r\n\r\n{}\r\n",
            req.model
        )
        .as_bytes(),
    );
    body.extend_from_slice(
        format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"{filename}\"\r\nContent-Type: {mime}\r\n\r\n"
        )
        .as_bytes(),
    );
    body.extend_from_slice(&req.bytes);
    body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
    body
}

/// Decodes an `/audio/transcriptions` response into its transcript.
pub fn parse_transcription_response(body: &str) -> Result<String, ProviderError> {
    let value: Value = serde_json::from_str(body)
        .map_err(|err| ProviderError::Decode(format!("invalid transcription response: {err}")))?;
    value
        .get("text")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .ok_or_else(|| ProviderError::Decode("transcription response has no `text`".to_owned()))
}

/// Decodes a `/embeddings` response body into one vector per input, ordered by
/// the upstream `index` field.
pub fn parse_embeddings(body: &str) -> Result<Vec<Vec<f32>>, ProviderError> {
    let value: Value = serde_json::from_str(body)
        .map_err(|err| ProviderError::Decode(format!("invalid embeddings response: {err}")))?;

    let data = value.get("data").and_then(Value::as_array).ok_or_else(|| {
        ProviderError::Decode("embeddings response has no `data` array".to_owned())
    })?;

    let mut indexed: Vec<(u64, Vec<f32>)> = Vec::with_capacity(data.len());
    for (position, item) in data.iter().enumerate() {
        let index = item
            .get("index")
            .and_then(Value::as_u64)
            .unwrap_or(position as u64);
        let embedding = item
            .get("embedding")
            .and_then(Value::as_array)
            .ok_or_else(|| {
                ProviderError::Decode("embedding entry has no `embedding` array".to_owned())
            })?
            .iter()
            .map(|component| {
                component.as_f64().map(|value| value as f32).ok_or_else(|| {
                    ProviderError::Decode("embedding component is not a number".to_owned())
                })
            })
            .collect::<Result<Vec<f32>, ProviderError>>()?;
        indexed.push((index, embedding));
    }
    indexed.sort_by_key(|(index, _)| *index);
    Ok(indexed
        .into_iter()
        .map(|(_, embedding)| embedding)
        .collect())
}

#[async_trait]
impl ModelProvider for OpenAiProvider {
    fn name(&self) -> &'static str {
        "openai"
    }

    fn capabilities(&self, model: &str) -> ModelCapabilities {
        openai_capabilities(model)
    }

    /// Issues `POST {base_url}/chat/completions` with `stream: true`.
    ///
    /// Cancellation: the returned [`EventStream`] owns the response body, so
    /// dropping it (directly, or by losing a `tokio::select!` branch) drops the
    /// underlying HTTP connection and aborts the upstream request. The initial
    /// `send()` future is likewise cancel safe — dropping it before completion
    /// cancels the request. Callers that want an explicit signal can do:
    ///
    /// ```ignore
    /// tokio::select! {
    ///     biased;
    ///     _ = cancel.cancelled() => return Err(ProviderError::Cancelled),
    ///     event = stream.next() => { /* ... */ }
    /// }
    /// ```
    async fn stream_chat(&self, req: ChatRequest) -> Result<EventStream, ProviderError> {
        let url = self.endpoint("chat/completions");
        let body = build_chat_body(&req);
        let decoder = OpenAiStreamDecoder::new(req.model);
        self.stream_with(&url, &body, decoder).await
    }

    async fn embed(&self, req: EmbedRequest) -> Result<Vec<Vec<f32>>, ProviderError> {
        let url = self.endpoint("embeddings");
        let body = json!({ "model": req.model, "input": req.input });

        let response = self
            .client
            .post(&url)
            .bearer_auth(&self.api_key)
            .json(&body)
            .send()
            .await
            .map_err(|err| ProviderError::Transport(err.to_string()))?;

        let status = response.status();
        if !status.is_success() {
            let body = response.text().await.unwrap_or_default();
            return Err(ProviderError::Http {
                status: status.as_u16(),
                body: truncate_body(&body),
            });
        }

        let text = response
            .text()
            .await
            .map_err(|err| ProviderError::Transport(err.to_string()))?;
        parse_embeddings(&text)
    }

    async fn generate_image(&self, req: ImageRequest) -> Result<ImageResponse, ProviderError> {
        if req.prompt.trim().is_empty() {
            return Err(ProviderError::Unsupported(
                "image prompt is empty".to_owned(),
            ));
        }
        let url = self.endpoint("images/generations");
        let mut body = json!({
            "model": req.model,
            "prompt": req.prompt,
            "n": req.count.clamp(1, 4),
        });
        if let Some(size) = req.size.as_deref().filter(|value| !value.trim().is_empty()) {
            body["size"] = json!(size);
        }
        if let Some(quality) = req
            .quality
            .as_deref()
            .filter(|value| !value.trim().is_empty())
        {
            body["quality"] = json!(quality);
        }
        if req.model.starts_with("dall-e") {
            body["response_format"] = json!("b64_json");
        }
        let response = self
            .client
            .post(&url)
            .bearer_auth(&self.api_key)
            .json(&body)
            .send()
            .await
            .map_err(|err| ProviderError::Transport(err.to_string()))?;
        let status = response.status();
        if !status.is_success() {
            let body = response.text().await.unwrap_or_default();
            return Err(ProviderError::Http {
                status: status.as_u16(),
                body: truncate_body(&body),
            });
        }
        let text = response
            .text()
            .await
            .map_err(|err| ProviderError::Transport(err.to_string()))?;
        parse_image_response(&text)
    }

    async fn edit_image(&self, req: EditImageRequest) -> Result<ImageResponse, ProviderError> {
        if req.prompt.trim().is_empty() {
            return Err(ProviderError::Unsupported(
                "image edit prompt is empty".to_owned(),
            ));
        }
        if req.images.is_empty() {
            return Err(ProviderError::Unsupported(
                "image editing requires at least one image".to_owned(),
            ));
        }
        let mut payloads: Vec<&[u8]> = Vec::with_capacity(req.images.len() + 1);
        for image in &req.images {
            if image.bytes.is_empty() {
                return Err(ProviderError::Unsupported("image file is empty".to_owned()));
            }
            if image.bytes.len() > MAX_IMAGE_EDIT_BYTES {
                return Err(ProviderError::Decode(format!(
                    "image file exceeds the {MAX_IMAGE_EDIT_BYTES} byte limit"
                )));
            }
            payloads.push(&image.bytes);
        }
        if let Some(mask) = &req.mask {
            if mask.bytes.is_empty() {
                return Err(ProviderError::Unsupported("mask image is empty".to_owned()));
            }
            if mask.bytes.len() > MAX_IMAGE_EDIT_BYTES {
                return Err(ProviderError::Decode(format!(
                    "mask image exceeds the {MAX_IMAGE_EDIT_BYTES} byte limit"
                )));
            }
            payloads.push(&mask.bytes);
        }
        let mut boundary = format!(
            "----lanting-edit-{}-{}",
            std::process::id(),
            IMAGE_EDIT_BOUNDARY.fetch_add(1, Ordering::Relaxed)
        );
        while payloads.iter().any(|bytes| {
            bytes
                .windows(boundary.len())
                .any(|window| window == boundary.as_bytes())
        }) {
            boundary.push('x');
        }
        let body = build_image_edit_body(&boundary, &req);
        let response = self
            .client
            .post(self.endpoint("images/edits"))
            .bearer_auth(&self.api_key)
            .header(
                reqwest::header::CONTENT_TYPE,
                format!("multipart/form-data; boundary={boundary}"),
            )
            .body(body)
            .send()
            .await
            .map_err(|err| ProviderError::Transport(err.to_string()))?;
        let status = response.status();
        if !status.is_success() {
            let body = response.text().await.unwrap_or_default();
            return Err(ProviderError::Http {
                status: status.as_u16(),
                body: truncate_body(&body),
            });
        }
        let text = response
            .text()
            .await
            .map_err(|err| ProviderError::Transport(err.to_string()))?;
        parse_image_response(&text)
    }

    async fn generate_video(&self, req: VideoRequest) -> Result<VideoResponse, ProviderError> {
        if req.prompt.trim().is_empty() {
            return Err(ProviderError::Unsupported(
                "video prompt is empty".to_owned(),
            ));
        }
        let mut body = json!({ "model": req.model, "prompt": req.prompt });
        if let Some(size) = req.size.as_deref().filter(|value| !value.trim().is_empty()) {
            body["size"] = json!(size);
        }
        if let Some(seconds) = req.seconds {
            body["seconds"] = json!(seconds.to_string());
        }
        let job = self.submit_video_job("videos", &body).await?;
        let job = self.wait_for_video(job).await?;
        self.download_video(&job.id).await
    }

    async fn remix_video(&self, req: RemixVideoRequest) -> Result<VideoResponse, ProviderError> {
        let video_id = req.video_id.trim();
        if video_id.is_empty() {
            return Err(ProviderError::Unsupported("video id is empty".to_owned()));
        }
        if req.prompt.trim().is_empty() {
            return Err(ProviderError::Unsupported(
                "remix prompt is empty".to_owned(),
            ));
        }
        let body = build_remix_video_body(&req);
        let path = format!("videos/{video_id}/remix");
        let job = self.submit_video_job(&path, &body).await?;
        let job = self.wait_for_video(job).await?;
        self.download_video(&job.id).await
    }

    async fn synthesize_speech(&self, req: SpeechRequest) -> Result<SpeechResponse, ProviderError> {
        if req.input.trim().is_empty() {
            return Err(ProviderError::Unsupported(
                "speech input is empty".to_owned(),
            ));
        }
        let body = build_speech_body(&req);
        let response = self
            .client
            .post(self.endpoint("audio/speech"))
            .bearer_auth(&self.api_key)
            .json(&body)
            .send()
            .await
            .map_err(|err| ProviderError::Transport(err.to_string()))?;
        let status = response.status();
        if !status.is_success() {
            let body = response.text().await.unwrap_or_default();
            return Err(ProviderError::Http {
                status: status.as_u16(),
                body: truncate_body(&body),
            });
        }
        if response
            .content_length()
            .is_some_and(|len| len > MAX_SPEECH_BYTES as u64)
        {
            return Err(ProviderError::Decode(format!(
                "synthesized speech exceeds the {MAX_SPEECH_BYTES} byte limit"
            )));
        }
        let bytes = response
            .bytes()
            .await
            .map_err(|err| ProviderError::Transport(err.to_string()))?;
        if bytes.is_empty() {
            return Err(ProviderError::Decode(
                "speech response contained no audio".to_owned(),
            ));
        }
        if bytes.len() > MAX_SPEECH_BYTES {
            return Err(ProviderError::Decode(format!(
                "synthesized speech exceeds the {MAX_SPEECH_BYTES} byte limit"
            )));
        }
        Ok(SpeechResponse {
            bytes: bytes.to_vec(),
            mime: speech_mime(&req.format).to_owned(),
        })
    }

    async fn transcribe_audio(&self, req: TranscriptionRequest) -> Result<String, ProviderError> {
        if req.bytes.is_empty() {
            return Err(ProviderError::Unsupported("audio file is empty".to_owned()));
        }
        if req.bytes.len() > MAX_AUDIO_BYTES {
            return Err(ProviderError::Decode(format!(
                "audio file exceeds the {MAX_AUDIO_BYTES} byte limit"
            )));
        }
        let mut boundary = format!(
            "----lanting-audio-{}-{}",
            std::process::id(),
            AUDIO_BOUNDARY.fetch_add(1, Ordering::Relaxed)
        );
        while req
            .bytes
            .windows(boundary.len())
            .any(|window| window == boundary.as_bytes())
        {
            boundary.push('x');
        }
        let body = build_transcription_body(&boundary, &req);
        let response = self
            .client
            .post(self.endpoint("audio/transcriptions"))
            .bearer_auth(&self.api_key)
            .header(
                reqwest::header::CONTENT_TYPE,
                format!("multipart/form-data; boundary={boundary}"),
            )
            .body(body)
            .send()
            .await
            .map_err(|err| ProviderError::Transport(err.to_string()))?;
        let status = response.status();
        if !status.is_success() {
            let body = response.text().await.unwrap_or_default();
            return Err(ProviderError::Http {
                status: status.as_u16(),
                body: truncate_body(&body),
            });
        }
        let text = response
            .text()
            .await
            .map_err(|err| ProviderError::Transport(err.to_string()))?;
        parse_transcription_response(&text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sse::{SseParser, parse_all};
    use crate::transport::MAX_ERROR_BODY;

    const TEXT_SSE: &[u8] = include_bytes!("../tests/fixtures/text.sse");
    const USAGE_SSE: &[u8] = include_bytes!("../tests/fixtures/usage.sse");
    const TOOL_CALLS_SSE: &[u8] = include_bytes!("../tests/fixtures/tool_calls.sse");
    const REASONING_SSE: &[u8] = include_bytes!("../tests/fixtures/reasoning.sse");

    fn decode_fixture(bytes: &[u8], model: &str) -> Vec<StreamEvent> {
        let mut decoder = OpenAiStreamDecoder::new(model);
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
    fn text_stream_decodes_to_deltas_and_finish() {
        let events = decode_fixture(TEXT_SSE, "gpt-4o-mini");
        assert_eq!(
            events,
            vec![
                started("gpt-4o-mini"),
                StreamEvent::TextDelta {
                    text: "Hello".to_owned()
                },
                StreamEvent::TextDelta {
                    text: ", world".to_owned()
                },
                StreamEvent::Finished {
                    stop_reason: "stop".to_owned()
                },
            ]
        );
    }

    #[test]
    fn usage_chunk_is_reported_after_finish() {
        let events = decode_fixture(USAGE_SSE, "gpt-4o-mini");
        assert_eq!(
            events,
            vec![
                started("gpt-4o-mini"),
                StreamEvent::TextDelta {
                    text: "done".to_owned()
                },
                StreamEvent::Finished {
                    stop_reason: "stop".to_owned()
                },
                StreamEvent::Usage {
                    input_tokens: 12,
                    output_tokens: 5
                },
            ]
        );
    }

    #[test]
    fn fragmented_tool_calls_accumulate_and_complete() {
        let events = decode_fixture(TOOL_CALLS_SSE, "gpt-4o-mini");
        assert_eq!(
            events,
            vec![
                started("gpt-4o-mini"),
                StreamEvent::ToolCallDelta {
                    index: 0,
                    id: Some("call_abc".to_owned()),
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
                StreamEvent::ToolCallDelta {
                    index: 1,
                    id: Some("call_def".to_owned()),
                    name: Some("get_time".to_owned()),
                    args_delta: "{\"tz\":\"UTC\"}".to_owned(),
                },
                StreamEvent::ToolCallComplete {
                    index: 0,
                    id: "call_abc".to_owned(),
                    name: "get_weather".to_owned(),
                    args: json!({ "city": "Paris" }),
                },
                StreamEvent::ToolCallComplete {
                    index: 1,
                    id: "call_def".to_owned(),
                    name: "get_time".to_owned(),
                    args: json!({ "tz": "UTC" }),
                },
                StreamEvent::Finished {
                    stop_reason: "tool_calls".to_owned()
                },
            ]
        );
    }

    #[test]
    fn reasoning_deltas_decode_and_comments_are_skipped() {
        let events = decode_fixture(REASONING_SSE, "gpt-4o-mini");
        assert_eq!(
            events,
            vec![
                started("gpt-4o-mini"),
                StreamEvent::ReasoningDelta {
                    text: "Let me ".to_owned()
                },
                StreamEvent::ReasoningDelta {
                    text: "think.".to_owned()
                },
                StreamEvent::TextDelta {
                    text: "Answer".to_owned()
                },
                StreamEvent::Finished {
                    stop_reason: "stop".to_owned()
                },
            ]
        );
    }

    #[test]
    fn chunked_byte_feed_matches_single_shot_decode() {
        let expected = decode_fixture(TOOL_CALLS_SSE, "gpt-4o-mini");

        let mut parser = SseParser::new();
        let mut decoder = OpenAiStreamDecoder::new("gpt-4o-mini");
        let mut events = Vec::new();
        for chunk in TOOL_CALLS_SSE.chunks(7) {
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
    fn decoder_reports_done_and_flushes_pending_tools() {
        let mut decoder = OpenAiStreamDecoder::new("gpt-4o-mini");
        let frame = SseFrame {
            event: None,
            data: "{\"choices\":[{\"index\":0,\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"call_1\",\"function\":{\"name\":\"shell\",\"arguments\":\"{\\\"cmd\\\":\\\"ls\\\"}\"}}]}}]}".to_owned(),
            id: None,
        };
        let events = decoder.decode(&frame).unwrap();
        assert_eq!(events.len(), 2);
        assert!(!decoder.is_done());

        let done = SseFrame {
            event: None,
            data: "[DONE]".to_owned(),
            id: None,
        };
        let events = decoder.decode(&done).unwrap();
        assert!(decoder.is_done());
        assert_eq!(
            events,
            vec![StreamEvent::ToolCallComplete {
                index: 0,
                id: "call_1".to_owned(),
                name: "shell".to_owned(),
                args: json!({ "cmd": "ls" }),
            }]
        );
    }

    #[test]
    fn done_and_empty_frames_yield_no_raw_events() {
        let done = SseFrame {
            event: None,
            data: "[DONE]".to_owned(),
            id: None,
        };
        assert!(decode_openai_chunk(&done).unwrap().is_empty());

        let empty = SseFrame::default();
        assert!(decode_openai_chunk(&empty).unwrap().is_empty());
    }

    #[test]
    fn invalid_json_frame_is_a_decode_error() {
        let frame = SseFrame {
            event: None,
            data: "{not json".to_owned(),
            id: None,
        };
        match decode_openai_chunk(&frame) {
            Err(ProviderError::Decode(message)) => {
                assert!(message.contains("invalid openai chunk"));
            }
            other => panic!("expected decode error, got {other:?}"),
        }
    }

    #[test]
    fn upstream_error_object_is_surfaced() {
        let frame = SseFrame {
            event: None,
            data: "{\"error\":{\"message\":\"quota exceeded\"}}".to_owned(),
            id: None,
        };
        match decode_openai_chunk(&frame) {
            Err(ProviderError::Decode(message)) => {
                assert!(message.contains("quota exceeded"));
            }
            other => panic!("expected decode error, got {other:?}"),
        }
    }

    #[test]
    fn unparsable_tool_arguments_are_kept_as_text() {
        assert_eq!(
            parse_tool_args("{\"a\":1}"),
            json!({ "a": 1 }),
            "valid JSON is parsed"
        );
        assert_eq!(parse_tool_args("   "), json!({}));
        assert_eq!(
            parse_tool_args("{\"a\":"),
            Value::String("{\"a\":".to_owned())
        );
    }

    #[test]
    fn chat_body_maps_parts_to_openai_messages() {
        let req = ChatRequest {
            model: "gpt-4o-mini".to_owned(),
            system: Some("be brief".to_owned()),
            messages: vec![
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

        let body = build_chat_body(&req);
        assert_eq!(body["model"], json!("gpt-4o-mini"));
        assert_eq!(body["stream"], json!(true));
        assert_eq!(body["stream_options"], json!({ "include_usage": true }));
        assert_eq!(body["max_tokens"], json!(256));
        assert_eq!(body["temperature"], json!(0.5));
        assert_eq!(
            body["tools"],
            json!([{
                "type": "function",
                "function": {
                    "name": "shell",
                    "description": "run a command",
                    "parameters": { "type": "object" }
                }
            }])
        );

        let messages = body["messages"].as_array().unwrap();
        assert_eq!(messages.len(), 4);
        assert_eq!(
            messages[0],
            json!({ "role": "system", "content": "be brief" })
        );
        assert_eq!(messages[1], json!({ "role": "user", "content": "hello" }));
        assert_eq!(
            messages[2],
            json!({
                "role": "assistant",
                "content": "checking",
                "tool_calls": [{
                    "id": "call_1",
                    "type": "function",
                    "function": { "name": "shell", "arguments": "{\"cmd\":\"ls\"}" }
                }]
            })
        );
        assert_eq!(
            messages[3],
            json!({ "role": "tool", "tool_call_id": "call_1", "content": "total 0" })
        );
    }

    #[test]
    fn chat_body_encodes_images_as_content_blocks() {
        let req = ChatRequest {
            model: "gpt-4o".to_owned(),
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

        let body = build_chat_body(&req);
        assert!(body.get("tools").is_none());
        assert!(body.get("max_tokens").is_none());
        let content = &body["messages"][0]["content"];
        assert_eq!(
            content[0],
            json!({ "type": "text", "text": "what is this" })
        );
        assert_eq!(
            content[1],
            json!({ "type": "image_url", "image_url": { "url": "https://example.invalid/cat.png" } })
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
    fn embeddings_are_parsed_and_sorted_by_index() {
        let body = r#"{"object":"list","data":[
            {"object":"embedding","index":1,"embedding":[0.5,-1.0]},
            {"object":"embedding","index":0,"embedding":[0.25,2.0]}
        ]}"#;
        let vectors = parse_embeddings(body).unwrap();
        assert_eq!(vectors, vec![vec![0.25, 2.0], vec![0.5, -1.0]]);

        assert!(matches!(
            parse_embeddings("{\"data\":[]}"),
            Ok(vectors) if vectors.is_empty()
        ));
        assert!(matches!(
            parse_embeddings("{}"),
            Err(ProviderError::Decode(_))
        ));
        assert!(matches!(
            parse_embeddings("not json"),
            Err(ProviderError::Decode(_))
        ));
    }

    #[test]
    fn capabilities_cover_known_families_and_fall_back() {
        let gpt4o = openai_capabilities("gpt-4o-mini");
        assert!(gpt4o.tools && gpt4o.vision && !gpt4o.reasoning && gpt4o.prompt_cache);

        let reasoning = openai_capabilities("o3-mini");
        assert!(reasoning.reasoning && reasoning.tools);

        let unknown = openai_capabilities("some-local-model");
        assert_eq!(unknown, ModelCapabilities::conservative());
    }

    #[test]
    fn base_url_is_normalised() {
        let provider = OpenAiProvider::new("sk-test-0000", "https://gateway.invalid/v1/");
        assert_eq!(provider.base_url(), "https://gateway.invalid/v1");
        assert_eq!(
            provider.endpoint("chat/completions"),
            "https://gateway.invalid/v1/chat/completions"
        );

        let defaulted = OpenAiProvider::new("sk-test-0000", "");
        assert_eq!(defaulted.base_url(), OpenAiProvider::DEFAULT_BASE_URL);
        assert_eq!(defaulted.name(), "openai");
        assert_eq!(
            defaulted.capabilities("gpt-4o"),
            openai_capabilities("gpt-4o")
        );

        let rendered = format!("{provider:?}");
        assert!(rendered.contains("<redacted>"));
        assert!(!rendered.contains("sk-test-0000"));
    }

    #[test]
    fn long_error_bodies_are_truncated_on_a_char_boundary() {
        let body = "é".repeat(MAX_ERROR_BODY);
        let truncated = truncate_body(&body);
        assert!(truncated.ends_with("..."));
        assert!(truncated.len() <= MAX_ERROR_BODY + 3);
        assert_eq!(truncate_body("short"), "short");
    }

    #[test]
    fn attachment_parts_are_rendered_as_text_context() {
        let req = ChatRequest {
            model: "gpt-4o".to_owned(),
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
        let body = build_chat_body(&req);
        assert_eq!(
            body["messages"][0]["content"],
            json!("[attachment: notes.md (text/markdown)]\nattached body")
        );
    }

    #[test]
    fn image_generation_response_accepts_url_and_base64() {
        let response = parse_image_response(
            r#"{"data":[{"url":"https://images.example/a.png","revised_prompt":"a red fox"},{"b64_json":"QUJD"}]}"#,
        )
        .unwrap();
        assert_eq!(response.revised_prompt.as_deref(), Some("a red fox"));
        assert_eq!(response.images.len(), 2);
        assert_eq!(
            response.images[0].url.as_deref(),
            Some("https://images.example/a.png")
        );
        assert_eq!(response.images[1].b64_json.as_deref(), Some("QUJD"));
        assert!(matches!(
            parse_image_response(r#"{"data":[]}"#),
            Err(ProviderError::Decode(_))
        ));
    }

    #[test]
    fn video_job_states_are_decoded() {
        let queued = parse_video_job(r#"{"id":"video_1","status":"queued"}"#).unwrap();
        assert_eq!(queued.id, "video_1");
        assert_eq!(queued.status, VideoJobStatus::Queued);
        assert_eq!(queued.error, None);

        let running =
            parse_video_job(r#"{"id":"video_1","status":"in_progress","progress":42}"#).unwrap();
        assert_eq!(running.status, VideoJobStatus::InProgress);

        let done = parse_video_job(r#"{"id":"video_1","status":"completed"}"#).unwrap();
        assert_eq!(done.status, VideoJobStatus::Completed);

        let failed = parse_video_job(
            r#"{"id":"video_1","status":"failed","error":{"message":"content policy"}}"#,
        )
        .unwrap();
        assert_eq!(failed.status, VideoJobStatus::Failed);
        assert_eq!(failed.error.as_deref(), Some("content policy"));

        assert!(matches!(
            parse_video_job(r#"{"id":"video_1","status":"mystery"}"#),
            Err(ProviderError::Decode(_))
        ));
        assert!(matches!(
            parse_video_job(r#"{"status":"queued"}"#),
            Err(ProviderError::Decode(_))
        ));
    }

    #[test]
    fn remix_video_body_carries_the_prompt() {
        let body = build_remix_video_body(&RemixVideoRequest {
            video_id: "video_123".to_owned(),
            prompt: "make it rain".to_owned(),
        });
        assert_eq!(body, json!({ "prompt": "make it rain" }));
    }

    #[test]
    fn speech_body_and_mime_follow_the_requested_format() {
        let body = build_speech_body(&SpeechRequest {
            model: "gpt-4o-mini-tts".to_owned(),
            input: "你好，世界".to_owned(),
            voice: "alloy".to_owned(),
            format: "WAV".to_owned(),
        });
        assert_eq!(
            body,
            json!({
                "model": "gpt-4o-mini-tts",
                "input": "你好，世界",
                "voice": "alloy",
                "response_format": "wav",
            })
        );
        assert_eq!(speech_mime("mp3"), "audio/mpeg");
        assert_eq!(speech_mime("WAV"), "audio/wav");
        assert_eq!(speech_mime("opus"), "audio/ogg");
        assert_eq!(speech_mime("unknown"), "audio/mpeg");
    }

    #[test]
    fn reasoning_effort_is_sent_for_reasoning_models_only() {
        let req = ChatRequest {
            model: "o3".to_owned(),
            system: None,
            messages: Vec::new(),
            tools: Vec::new(),
            max_output_tokens: None,
            temperature: None,
            reasoning_effort: Some(crate::ReasoningEffort::High),
        };
        assert_eq!(build_chat_body(&req)["reasoning_effort"], json!("high"));

        let non_reasoning = ChatRequest {
            model: "gpt-4o".to_owned(),
            ..req.clone()
        };
        assert!(
            build_chat_body(&non_reasoning)
                .get("reasoning_effort")
                .is_none()
        );
    }

    #[test]
    fn transcription_multipart_and_response_are_encoded() {
        let req = TranscriptionRequest {
            model: "gpt-4o-mini-transcribe".to_owned(),
            filename: "note \"one\".mp3".to_owned(),
            mime: "audio/mpeg".to_owned(),
            bytes: vec![1, 2, 3, 4],
        };
        let body = build_transcription_body("BOUNDARY", &req);
        let text = String::from_utf8_lossy(&body);
        assert!(text.contains("name=\"model\"\r\n\r\ngpt-4o-mini-transcribe"));
        assert!(text.contains("filename=\"note _one_.mp3\""));
        assert!(text.contains("Content-Type: audio/mpeg"));
        assert!(body.windows(4).any(|window| window == [1, 2, 3, 4]));
        assert!(text.ends_with("\r\n--BOUNDARY--\r\n"));

        assert_eq!(
            parse_transcription_response(r#"{"text":"hello world"}"#).unwrap(),
            "hello world"
        );
        assert!(matches!(
            parse_transcription_response(r#"{"error":"bad"}"#),
            Err(ProviderError::Decode(_))
        ));
    }

    #[test]
    fn image_edit_multipart_includes_prompt_images_and_mask() {
        let req = EditImageRequest {
            model: "gpt-image-1".to_owned(),
            prompt: "add a hat".to_owned(),
            images: vec![ImageEditInput {
                filename: "fox.png".to_owned(),
                mime: "image/png".to_owned(),
                bytes: vec![1, 2, 3],
            }],
            mask: Some(ImageEditInput {
                filename: "mask.png".to_owned(),
                mime: "image/png".to_owned(),
                bytes: vec![4, 5],
            }),
            size: Some("1024x1024".to_owned()),
            quality: Some("high".to_owned()),
            count: 1,
        };
        let body = build_image_edit_body("B", &req);
        let text = String::from_utf8_lossy(&body);
        assert!(text.contains("name=\"prompt\"\r\n\r\nadd a hat"));
        assert!(text.contains("name=\"model\"\r\n\r\ngpt-image-1"));
        assert!(text.contains("name=\"image\"; filename=\"fox.png\""));
        assert!(text.contains("name=\"mask\"; filename=\"mask.png\""));
        assert!(text.contains("name=\"size\"\r\n\r\n1024x1024"));
        assert!(text.contains("name=\"quality\"\r\n\r\nhigh"));
        assert!(text.ends_with("--B--\r\n"));
    }
}
