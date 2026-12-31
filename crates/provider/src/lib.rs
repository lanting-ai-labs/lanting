//! Model provider abstraction layer.
//!
//! The crate owns everything between the agent runtime and an upstream model
//! API:
//!
//! * [`ModelProvider`] — the transport agnostic trait every adapter implements;
//! * [`StreamEvent`] — a *normalized* streaming vocabulary that maps one to one
//!   onto `lanting_types::RunEventKind`, so the runtime never has to know which vendor
//!   produced a chunk;
//! * [`sse`] — an incremental, transport decoupled Server-Sent Events parser;
//! * [`openai`] — an adapter for OpenAI;
//! * [`anthropic`] — an adapter for the Anthropic Messages API;
//! * [`gemini`] — an adapter for Gemini `streamGenerateContent`;
//! * [`openai_compat`] — an adapter for OpenAI compatible gateways (vLLM,
//!   Ollama, OpenRouter, DeepSeek);
//! * [`capabilities`] — the capability matrix and the model catalogue;
//! * [`registry`] — the provider factory and cache;
//! * [`mock`] — a scripted, offline adapter used by runtime tests.
//!
//! Message content reuses `lanting_types::Part` / `lanting_types::Role`; no second message
//! model is introduced here.

use std::pin::Pin;

use async_trait::async_trait;
use futures_util::Stream;
use lanting_types::{Part, Role};
use serde::{Deserialize, Serialize};

pub mod anthropic;
pub mod capabilities;
pub mod gemini;
pub mod mock;
pub mod model_reference;
pub mod openai;
pub mod openai_compat;
pub mod registry;
pub mod sse;
mod transport;

pub use anthropic::AnthropicProvider;
pub use capabilities::{
    ModelInfo, capabilities_for, known_models, model_config_selector, parse_model_config_selector,
    provider_for_model, upstream_model_id,
};
pub use gemini::GeminiProvider;
pub use mock::{MockProvider, ScriptedTurn};
pub use model_reference::{ModelReference, ModelReferenceKind, ModelRole, parse_model_reference};
pub use openai::OpenAiProvider;
pub use openai_compat::{CapabilitiesProfile, CompatOptions, OpenAiCompatProvider};
pub use registry::{
    ProviderRegistry, SUPPORTED_PROVIDERS, build_provider, build_provider_with_capabilities,
    canonical_provider_name,
};
pub use sse::{SseFrame, SseParser};

/// What a model can do, as far as the runtime is concerned.
///
/// Adapters report this per model so the runtime can degrade gracefully
/// (drop tool specs, strip images, skip reasoning knobs) instead of failing on
/// the wire.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelCapabilities {
    /// Whether the model accepts tool definitions and may emit tool calls.
    pub tools: bool,
    /// Whether the model accepts image inputs.
    pub vision: bool,
    /// Whether the model emits reasoning/thinking content.
    pub reasoning: bool,
    /// Whether the upstream supports prompt caching hints.
    pub prompt_cache: bool,
    /// Maximum prompt + completion tokens the model accepts.
    pub max_context_tokens: u32,
    /// Maximum tokens the model may generate in one turn.
    pub max_output_tokens: u32,
}

impl ModelCapabilities {
    /// The safe default for an unknown model: text in, text out, no extras.
    pub const fn conservative() -> Self {
        Self {
            tools: false,
            vision: false,
            reasoning: false,
            prompt_cache: false,
            max_context_tokens: 8_192,
            max_output_tokens: 1_024,
        }
    }
}

impl Default for ModelCapabilities {
    fn default() -> Self {
        Self::conservative()
    }
}

/// A single chat message handed to a provider.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ChatMessage {
    /// Author role.
    pub role: Role,
    /// Ordered content parts (see `lanting_types::Part`).
    pub parts: Vec<Part>,
}

impl ChatMessage {
    /// Builds a message from a role and its parts.
    pub fn new(role: Role, parts: Vec<Part>) -> Self {
        Self { role, parts }
    }
}

/// A tool the model is allowed to call.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ToolSpec {
    /// Tool name as the model must spell it.
    pub name: String,
    /// Human readable description shown to the model.
    pub description: String,
    /// JSON Schema describing the arguments object.
    pub schema: serde_json::Value,
}

/// A complete chat completion request.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ChatRequest {
    /// Model identifier.
    pub model: String,
    /// Optional system prompt, hoisted out of `messages`.
    pub system: Option<String>,
    /// Conversation so far, oldest first.
    pub messages: Vec<ChatMessage>,
    /// Tools available for this turn (empty when none).
    pub tools: Vec<ToolSpec>,
    /// Upper bound on generated tokens, when the caller wants one.
    pub max_output_tokens: Option<u32>,
    /// Sampling temperature, when the caller wants one.
    pub temperature: Option<f32>,
    /// How much reasoning effort a reasoning model should spend, when set.
    pub reasoning_effort: Option<ReasoningEffort>,
}

/// How much reasoning effort a reasoning model should spend on a turn.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReasoningEffort {
    /// Shortest reasoning, for simple turns.
    Minimal,
    /// Light reasoning.
    Low,
    /// Balanced reasoning.
    Medium,
    /// Deepest reasoning.
    High,
}

impl ReasoningEffort {
    /// Wire name used by providers (`minimal`, `low`, `medium`, `high`).
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Minimal => "minimal",
            Self::Low => "low",
            Self::Medium => "medium",
            Self::High => "high",
        }
    }

    /// Parses a wire name; unknown values return `None`.
    pub fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "minimal" => Some(Self::Minimal),
            "low" => Some(Self::Low),
            "medium" => Some(Self::Medium),
            "high" => Some(Self::High),
            _ => None,
        }
    }
}

/// An embedding request.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct EmbedRequest {
    /// Embedding model identifier.
    pub model: String,
    /// Inputs to embed, in order.
    pub input: Vec<String>,
}

/// A request to generate one or more images from a text prompt.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImageRequest {
    /// Image model identifier.
    pub model: String,
    /// Text prompt.
    pub prompt: String,
    /// Number of images to generate.
    pub count: u8,
    /// Optional vendor size such as `1024x1024`.
    pub size: Option<String>,
    /// Optional quality hint.
    pub quality: Option<String>,
}

/// One image returned by a provider.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GeneratedImage {
    /// Public or signed image URL, when the provider returns one.
    pub url: Option<String>,
    /// Base64 image bytes, when the provider returns inline data.
    pub b64_json: Option<String>,
}

/// Provider response for one image-generation request.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImageResponse {
    /// Generated images in request order.
    pub images: Vec<GeneratedImage>,
    /// Provider-rewritten prompt, when supplied.
    pub revised_prompt: Option<String>,
}

/// One image file sent to an image edit request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ImageEditInput {
    /// File name used in the multipart form.
    pub filename: String,
    /// MIME type of the image.
    pub mime: String,
    /// Encoded image bytes.
    pub bytes: Vec<u8>,
}

/// A request to edit one or more existing images with a prompt.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EditImageRequest {
    /// Image model identifier.
    pub model: String,
    /// Text prompt describing the edit.
    pub prompt: String,
    /// Source images, at least one.
    pub images: Vec<ImageEditInput>,
    /// Optional mask image (transparent regions are editable).
    pub mask: Option<ImageEditInput>,
    /// Optional vendor size such as `1024x1024`.
    pub size: Option<String>,
    /// Optional quality hint.
    pub quality: Option<String>,
    /// Number of images to generate.
    pub count: u8,
}

/// A request to generate a video clip from a text prompt.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct VideoRequest {
    /// Video model identifier.
    pub model: String,
    /// Text prompt.
    pub prompt: String,
    /// Optional vendor size such as `1280x720`.
    pub size: Option<String>,
    /// Optional clip length in seconds.
    pub seconds: Option<u8>,
}

/// One video returned by a provider.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GeneratedVideo {
    /// Encoded video bytes.
    pub bytes: Vec<u8>,
    /// MIME type of the encoded bytes.
    pub mime: String,
    /// Upstream job identifier, when the provider returns one.
    pub provider_id: Option<String>,
}

/// Provider response for one video-generation request.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct VideoResponse {
    /// Generated videos in request order.
    pub videos: Vec<GeneratedVideo>,
}

/// A request to remix an existing upstream video clip.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemixVideoRequest {
    /// Upstream video identifier.
    pub video_id: String,
    /// Prompt describing the change.
    pub prompt: String,
}

/// A request to synthesize speech from text.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpeechRequest {
    /// Speech model identifier.
    pub model: String,
    /// Text to speak.
    pub input: String,
    /// Voice identifier.
    pub voice: String,
    /// Audio container/codec such as `mp3` or `wav`.
    pub format: String,
}

/// Encoded speech audio returned by a provider.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpeechResponse {
    /// Encoded audio bytes.
    pub bytes: Vec<u8>,
    /// MIME type of the encoded audio.
    pub mime: String,
}

/// A request to transcribe speech from an audio file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TranscriptionRequest {
    /// Transcription model identifier.
    pub model: String,
    /// File name sent in the multipart form.
    pub filename: String,
    /// MIME type of the audio bytes.
    pub mime: String,
    /// Encoded audio bytes.
    pub bytes: Vec<u8>,
}

/// A normalized streaming event.
///
/// Every variant maps directly onto a `lanting_types::RunEventKind` (or onto a run
/// bookkeeping step) so the runtime can translate without vendor knowledge.
#[derive(Clone, Debug, PartialEq)]
pub enum StreamEvent {
    /// The upstream accepted the request and started streaming for `model`.
    Started {
        /// Model the upstream reports it is serving.
        model: String,
    },
    /// A chunk of assistant visible text.
    TextDelta {
        /// Delta text.
        text: String,
    },
    /// A chunk of assistant reasoning text.
    ReasoningDelta {
        /// Delta text.
        text: String,
    },
    /// A fragment of a tool call, addressed by its wire index.
    ToolCallDelta {
        /// Provider-assigned tool call index within this turn.
        index: u32,
        /// Tool call identifier, present on the first fragment only.
        id: Option<String>,
        /// Tool name, present on the first fragment only.
        name: Option<String>,
        /// Fragment of the JSON encoded arguments.
        args_delta: String,
    },
    /// A tool call that has been fully accumulated.
    ToolCallComplete {
        /// Provider-assigned tool call index within this turn.
        index: u32,
        /// Tool call identifier.
        id: String,
        /// Tool name.
        name: String,
        /// Parsed arguments.
        args: serde_json::Value,
    },
    /// Token accounting for the turn.
    Usage {
        /// Prompt tokens consumed.
        input_tokens: u32,
        /// Completion tokens produced.
        output_tokens: u32,
    },
    /// The upstream finished the turn.
    Finished {
        /// Provider stop reason (for example `stop` or `tool_calls`).
        stop_reason: String,
    },
}

/// A boxed stream of normalized events.
///
/// Dropping the stream is the cancellation mechanism: adapters own the upstream
/// response body inside the stream, so a dropped stream drops the connection.
pub type EventStream = Pin<Box<dyn Stream<Item = Result<StreamEvent, ProviderError>> + Send>>;

/// Errors surfaced by a provider adapter.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ProviderError {
    /// The upstream answered with a non-success HTTP status.
    #[error("upstream returned HTTP {status}: {body}")]
    Http {
        /// HTTP status code.
        status: u16,
        /// Response body (truncated for transport/logging hygiene).
        body: String,
    },
    /// The request could not be completed at the transport layer.
    #[error("transport error: {0}")]
    Transport(String),
    /// The upstream response could not be decoded.
    #[error("decode error: {0}")]
    Decode(String),
    /// The provider does not support the requested operation.
    #[error("unsupported: {0}")]
    Unsupported(String),
    /// The operation was cancelled by the caller.
    #[error("cancelled")]
    Cancelled,
}

/// The contract every model adapter implements.
#[async_trait]
pub trait ModelProvider: Send + Sync {
    /// Stable adapter name, used in logs and error messages.
    fn name(&self) -> &'static str;

    /// Capabilities of `model` as seen through this adapter.
    fn capabilities(&self, model: &str) -> ModelCapabilities;

    /// Starts a streaming chat completion.
    ///
    /// The returned stream yields normalized [`StreamEvent`]s and ends after
    /// [`StreamEvent::Finished`]. Dropping the stream cancels the upstream
    /// request.
    async fn stream_chat(&self, req: ChatRequest) -> Result<EventStream, ProviderError>;

    /// Embeds `req.input`, returning one vector per input in order.
    async fn embed(&self, req: EmbedRequest) -> Result<Vec<Vec<f32>>, ProviderError>;

    /// Generates images from a text prompt.
    ///
    /// Providers that do not implement image generation return
    /// [`ProviderError::Unsupported`].
    async fn generate_image(&self, _req: ImageRequest) -> Result<ImageResponse, ProviderError> {
        Err(ProviderError::Unsupported(
            "image generation is not supported by this provider".to_owned(),
        ))
    }

    /// Edits existing images with a text prompt.
    ///
    /// Providers that do not implement image editing return
    /// [`ProviderError::Unsupported`].
    async fn edit_image(&self, _req: EditImageRequest) -> Result<ImageResponse, ProviderError> {
        Err(ProviderError::Unsupported(
            "image editing is not supported by this provider".to_owned(),
        ))
    }

    /// Generates a video clip from a text prompt.
    ///
    /// Providers that do not implement video generation return
    /// [`ProviderError::Unsupported`].
    async fn generate_video(&self, _req: VideoRequest) -> Result<VideoResponse, ProviderError> {
        Err(ProviderError::Unsupported(
            "video generation is not supported by this provider".to_owned(),
        ))
    }

    /// Remixes an existing upstream video clip with a prompt.
    ///
    /// Providers that do not implement video remixing return
    /// [`ProviderError::Unsupported`].
    async fn remix_video(&self, _req: RemixVideoRequest) -> Result<VideoResponse, ProviderError> {
        Err(ProviderError::Unsupported(
            "video remixing is not supported by this provider".to_owned(),
        ))
    }

    /// Synthesizes speech audio from text.
    ///
    /// Providers that do not implement text-to-speech return
    /// [`ProviderError::Unsupported`].
    async fn synthesize_speech(
        &self,
        _req: SpeechRequest,
    ) -> Result<SpeechResponse, ProviderError> {
        Err(ProviderError::Unsupported(
            "speech synthesis is not supported by this provider".to_owned(),
        ))
    }

    /// Transcribes speech audio into text.
    ///
    /// Providers that do not implement speech-to-text return
    /// [`ProviderError::Unsupported`].
    async fn transcribe_audio(&self, _req: TranscriptionRequest) -> Result<String, ProviderError> {
        Err(ProviderError::Unsupported(
            "audio transcription is not supported by this provider".to_owned(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn conservative_capabilities_are_minimal() {
        let caps = ModelCapabilities::conservative();
        assert!(!caps.tools);
        assert!(!caps.vision);
        assert!(!caps.reasoning);
        assert!(!caps.prompt_cache);
        assert!(caps.max_context_tokens > 0);
        assert!(caps.max_output_tokens <= caps.max_context_tokens);
        assert_eq!(caps, ModelCapabilities::default());
    }

    #[test]
    fn chat_request_roundtrips_through_serde() {
        let req = ChatRequest {
            model: "demo-model".to_owned(),
            system: Some("be brief".to_owned()),
            messages: vec![ChatMessage::new(
                Role::User,
                vec![Part::Text {
                    text: "hi".to_owned(),
                }],
            )],
            tools: vec![ToolSpec {
                name: "shell".to_owned(),
                description: "run a command".to_owned(),
                schema: serde_json::json!({"type": "object"}),
            }],
            max_output_tokens: Some(64),
            temperature: Some(0.2),
            reasoning_effort: None,
        };

        let encoded = serde_json::to_string(&req).unwrap();
        let decoded: ChatRequest = serde_json::from_str(&encoded).unwrap();
        assert_eq!(decoded, req);
    }

    #[test]
    fn provider_error_renders_status_and_body() {
        let err = ProviderError::Http {
            status: 429,
            body: "rate limited".to_owned(),
        };
        assert_eq!(err.to_string(), "upstream returned HTTP 429: rate limited");
        assert_eq!(ProviderError::Cancelled.to_string(), "cancelled");
    }
}
