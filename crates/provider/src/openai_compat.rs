//! Adapter for OpenAI compatible gateways (vLLM, Ollama, OpenRouter, DeepSeek).
//!
//! [`OpenAiCompatProvider`] is [`crate::openai::OpenAiProvider`] with the
//! gateway differences made explicit:
//!
//! | Difference | Knob |
//! | --- | --- |
//! | endpoint | `base_url` (required) |
//! | `stream_options.include_usage` support | [`CompatOptions::send_stream_options`] |
//! | `delta.reasoning_content` / `delta.reasoning` | [`CompatOptions::reasoning_content_as_reasoning`] |
//! | `tool_choice` support | [`CompatOptions::supports_tool_choice`] |
//!
//! A [`CapabilitiesProfile`] bundles the transport defaults and the capability
//! table for a well known gateway. The decoding logic
//! ([`decode_compat_chunk`], [`CompatStreamDecoder`]) is pure, so it is tested
//! offline from `.sse` fixtures.

use std::fmt;

use async_trait::async_trait;
use serde_json::{Value, json};

use crate::capabilities::capabilities_for;
use crate::openai::{OpenAiProvider, build_chat_body, decode_openai_chunk};
use crate::sse::SseFrame;
use crate::transport::FrameDecoder;
use crate::{
    ChatRequest, EmbedRequest, EventStream, ModelCapabilities, ModelProvider, ProviderError,
    StreamEvent,
};

/// Which gateway sits behind the OpenAI compatible endpoint.
///
/// The profiles bundle two things: the capability values reported for a model
/// ([`CapabilitiesProfile::capabilities`]) and the transport defaults that match
/// the gateway's quirks ([`CapabilitiesProfile::defaults`]).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CapabilitiesProfile {
    /// Any other OpenAI compatible gateway: known-family capabilities, no
    /// `tool_choice` (conservative, since some gateways reject it).
    #[default]
    Generic,
    /// vLLM: full OpenAI surface, including `tool_choice` and
    /// `stream_options`.
    Vllm,
    /// Ollama: local daemon. No `stream_options` (older builds reject it) and no
    /// prompt caching hints.
    Ollama,
    /// OpenRouter: proxies many vendors behind vendor-prefixed model ids.
    OpenRouter,
    /// DeepSeek: `deepseek-reasoner` streams `reasoning_content`.
    DeepSeek,
    /// Caller supplied capabilities, returned verbatim for every model.
    Custom(ModelCapabilities),
}

impl CapabilitiesProfile {
    /// Capabilities reported for `model` under this profile.
    ///
    /// Every profile except [`CapabilitiesProfile::Custom`] resolves through
    /// [`capabilities_for`] with the `openai-compat` provider, so vendor
    /// prefixed ids (`anthropic/claude-sonnet-4-5`) and tagged ids
    /// (`llama3.1:8b`) resolve to their family values and unknown models fall
    /// back to [`ModelCapabilities::conservative`].
    pub fn capabilities(&self, model: &str) -> ModelCapabilities {
        match self {
            Self::Custom(caps) => *caps,
            Self::Ollama => {
                let mut caps = capabilities_for("openai-compat", model);
                // Ollama keeps models resident locally and exposes no prompt
                // cache hints, so never claim prompt caching.
                caps.prompt_cache = false;
                caps
            }
            Self::Generic | Self::Vllm | Self::OpenRouter | Self::DeepSeek => {
                capabilities_for("openai-compat", model)
            }
        }
    }

    /// Transport defaults for this gateway.
    pub fn defaults(&self) -> CompatOptions {
        match self {
            // vLLM implements the OpenAI surface, including `tool_choice`.
            Self::Vllm => CompatOptions {
                send_stream_options: true,
                reasoning_content_as_reasoning: true,
                supports_tool_choice: true,
            },
            // Ollama's OpenAI compatibility layer is the most conservative:
            // no `stream_options`, no `tool_choice`.
            Self::Ollama => CompatOptions {
                send_stream_options: false,
                reasoning_content_as_reasoning: true,
                supports_tool_choice: false,
            },
            // OpenRouter and DeepSeek both accept `stream_options` and
            // `tool_choice` and stream reasoning in `reasoning_content`.
            Self::OpenRouter | Self::DeepSeek => CompatOptions {
                send_stream_options: true,
                reasoning_content_as_reasoning: true,
                supports_tool_choice: true,
            },
            Self::Generic | Self::Custom(_) => CompatOptions {
                send_stream_options: true,
                reasoning_content_as_reasoning: true,
                supports_tool_choice: false,
            },
        }
    }
}

/// Per-gateway transport switches.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CompatOptions {
    /// Send `stream_options: { "include_usage": true }`.
    pub send_stream_options: bool,
    /// Report `delta.reasoning_content` / `delta.reasoning` as
    /// [`StreamEvent::ReasoningDelta`]; when `false` those fields are dropped.
    pub reasoning_content_as_reasoning: bool,
    /// Send `tool_choice: "auto"` whenever tools are attached.
    pub supports_tool_choice: bool,
}

impl Default for CompatOptions {
    fn default() -> Self {
        CapabilitiesProfile::Generic.defaults()
    }
}

/// Adapter for OpenAI compatible gateways, built on [`OpenAiProvider`].
pub struct OpenAiCompatProvider {
    inner: OpenAiProvider,
    profile: CapabilitiesProfile,
    options: CompatOptions,
}

impl fmt::Debug for OpenAiCompatProvider {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OpenAiCompatProvider")
            .field("inner", &self.inner)
            .field("profile", &self.profile)
            .field("options", &self.options)
            .finish()
    }
}

impl OpenAiCompatProvider {
    /// Builds a provider for `base_url` with the transport defaults of
    /// `profile`.
    ///
    /// An empty `base_url` falls back to
    /// [`OpenAiProvider::DEFAULT_BASE_URL`]; callers that require an explicit
    /// gateway should go through [`crate::registry::build_provider`], which
    /// rejects an empty `base_url` for `openai-compat`.
    pub fn new(
        api_key: impl Into<String>,
        base_url: impl Into<String>,
        profile: CapabilitiesProfile,
    ) -> Self {
        let options = profile.defaults();
        Self {
            inner: OpenAiProvider::new(api_key, base_url),
            profile,
            options,
        }
    }

    /// Replaces the HTTP client (proxy settings, timeouts, test transports).
    pub fn with_client(mut self, client: reqwest::Client) -> Self {
        self.inner = self.inner.with_client(client);
        self
    }

    /// Replaces every transport switch at once.
    pub fn with_options(mut self, options: CompatOptions) -> Self {
        self.options = options;
        self
    }

    /// Toggles `stream_options.include_usage`.
    pub fn with_send_stream_options(mut self, send: bool) -> Self {
        self.options.send_stream_options = send;
        self
    }

    /// Toggles whether reasoning fields become [`StreamEvent::ReasoningDelta`].
    pub fn with_reasoning_content_as_reasoning(mut self, enabled: bool) -> Self {
        self.options.reasoning_content_as_reasoning = enabled;
        self
    }

    /// Toggles `tool_choice: "auto"` on requests that carry tools.
    pub fn with_tool_choice(mut self, supported: bool) -> Self {
        self.options.supports_tool_choice = supported;
        self
    }

    /// Base URL requests are issued against, without a trailing slash.
    pub fn base_url(&self) -> &str {
        self.inner.base_url()
    }

    /// Profile this provider was built with.
    pub fn profile(&self) -> CapabilitiesProfile {
        self.profile
    }

    /// Transport switches in effect.
    pub fn options(&self) -> CompatOptions {
        self.options
    }
}

/// Encodes a [`ChatRequest`] into an OpenAI compatible request body, applying
/// the gateway switches on top of [`build_chat_body`].
pub fn build_compat_chat_body(req: &ChatRequest, options: &CompatOptions) -> Value {
    let mut body = build_chat_body(req);
    if let Some(object) = body.as_object_mut() {
        if !options.send_stream_options {
            object.remove("stream_options");
        }
        if let Some(effort) = req.reasoning_effort
            && capabilities_for("openai-compat", &req.model).reasoning
        {
            object.insert("reasoning_effort".to_owned(), json!(effort.as_str()));
        }
        if options.supports_tool_choice && !req.tools.is_empty() {
            object.insert("tool_choice".to_owned(), Value::String("auto".to_owned()));
        }
    }
    body
}

fn filter_events(events: Vec<StreamEvent>, options: &CompatOptions) -> Vec<StreamEvent> {
    if options.reasoning_content_as_reasoning {
        events
    } else {
        events
            .into_iter()
            .filter(|event| !matches!(event, StreamEvent::ReasoningDelta { .. }))
            .collect()
    }
}

/// Decodes one OpenAI compatible SSE frame, applying the compat switches.
///
/// This is the pure half of the adapter; tool call accumulation is
/// [`CompatStreamDecoder`]'s job.
pub fn decode_compat_chunk(
    frame: &SseFrame,
    options: &CompatOptions,
) -> Result<Vec<StreamEvent>, ProviderError> {
    Ok(filter_events(decode_openai_chunk(frame)?, options))
}

/// Stateful compat decoder: [`crate::openai::OpenAiStreamDecoder`] with the
/// compat switches applied to the events it produces.
#[derive(Debug)]
pub struct CompatStreamDecoder {
    inner: crate::openai::OpenAiStreamDecoder,
    options: CompatOptions,
}

impl CompatStreamDecoder {
    /// Creates a decoder that reports `model` in [`StreamEvent::Started`].
    pub fn new(model: impl Into<String>, options: CompatOptions) -> Self {
        Self {
            inner: crate::openai::OpenAiStreamDecoder::new(model),
            options,
        }
    }

    /// Whether the `[DONE]` sentinel has been observed.
    pub fn is_done(&self) -> bool {
        self.inner.is_done()
    }

    /// Decodes one frame, returning the events it produced.
    pub fn decode(&mut self, frame: &SseFrame) -> Result<Vec<StreamEvent>, ProviderError> {
        Ok(filter_events(self.inner.decode(frame)?, &self.options))
    }
}

impl FrameDecoder for CompatStreamDecoder {
    fn decode(&mut self, frame: &SseFrame) -> Result<Vec<StreamEvent>, ProviderError> {
        CompatStreamDecoder::decode(self, frame)
    }

    fn is_done(&self) -> bool {
        CompatStreamDecoder::is_done(self)
    }
}

#[async_trait]
impl ModelProvider for OpenAiCompatProvider {
    fn name(&self) -> &'static str {
        "openai-compat"
    }

    fn capabilities(&self, model: &str) -> ModelCapabilities {
        self.profile.capabilities(model)
    }

    /// Issues `POST {base_url}/chat/completions` with the compat body and
    /// decoder. Cancellation behaves like [`OpenAiProvider`].
    async fn stream_chat(&self, req: ChatRequest) -> Result<EventStream, ProviderError> {
        let url = self.inner.endpoint("chat/completions");
        let body = build_compat_chat_body(&req, &self.options);
        let decoder = CompatStreamDecoder::new(req.model, self.options);
        self.inner.stream_with(&url, &body, decoder).await
    }

    /// Embeddings are delegated unchanged to the underlying OpenAI client.
    async fn embed(&self, req: EmbedRequest) -> Result<Vec<Vec<f32>>, ProviderError> {
        self.inner.embed(req).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::openai::decode_openai_chunk;
    use crate::sse::parse_all;
    use crate::{ChatMessage, ToolSpec};
    use lanting_types::{Part, Role};
    use serde_json::json;

    const TEXT_SSE: &[u8] = include_bytes!("../tests/fixtures/text.sse");
    const REASONING_SSE: &[u8] = include_bytes!("../tests/fixtures/reasoning.sse");
    const TOOL_CALLS_SSE: &[u8] = include_bytes!("../tests/fixtures/tool_calls.sse");

    fn decode_fixture(bytes: &[u8], options: CompatOptions) -> Vec<StreamEvent> {
        let mut decoder = CompatStreamDecoder::new("gpt-4o-mini", options);
        let mut events = Vec::new();
        for frame in parse_all(bytes) {
            events.extend(decoder.decode(&frame).expect("frame decodes"));
        }
        events
    }

    fn request_with_tools() -> ChatRequest {
        ChatRequest {
            model: "llama3.1:8b".to_owned(),
            system: None,
            messages: vec![ChatMessage::new(
                Role::User,
                vec![Part::Text {
                    text: "hi".to_owned(),
                }],
            )],
            tools: vec![ToolSpec {
                name: "shell".to_owned(),
                description: "run a command".to_owned(),
                schema: json!({ "type": "object" }),
            }],
            max_output_tokens: None,
            temperature: None,
            reasoning_effort: None,
        }
    }

    #[test]
    fn compat_body_omits_stream_options_when_disabled() {
        let options = CompatOptions {
            send_stream_options: false,
            reasoning_content_as_reasoning: true,
            supports_tool_choice: false,
        };
        let body = build_compat_chat_body(&request_with_tools(), &options);
        assert_eq!(body["stream"], json!(true));
        assert!(body.get("stream_options").is_none());
        assert!(body.get("tool_choice").is_none());
        assert_eq!(body["tools"][0]["function"]["name"], json!("shell"));
    }

    #[test]
    fn compat_body_keeps_stream_options_and_adds_tool_choice_when_supported() {
        let options = CapabilitiesProfile::Vllm.defaults();
        let body = build_compat_chat_body(&request_with_tools(), &options);
        assert_eq!(body["stream_options"], json!({ "include_usage": true }));
        assert_eq!(body["tool_choice"], json!("auto"));
    }

    #[test]
    fn compat_body_does_not_add_tool_choice_without_tools() {
        let mut req = request_with_tools();
        req.tools.clear();
        let body = build_compat_chat_body(&req, &CapabilitiesProfile::Vllm.defaults());
        assert!(body.get("tools").is_none());
        assert!(body.get("tool_choice").is_none());
    }

    #[test]
    fn compat_decoder_matches_openai_for_plain_text() {
        let events = decode_fixture(TEXT_SSE, CompatOptions::default());
        let expected: Vec<StreamEvent> = parse_all(TEXT_SSE)
            .iter()
            .flat_map(|frame| decode_openai_chunk(frame).expect("frame decodes"))
            .collect();
        assert_eq!(
            events[0],
            StreamEvent::Started {
                model: "gpt-4o-mini".to_owned()
            }
        );
        assert_eq!(&events[1..], expected.as_slice());
    }

    #[test]
    fn compat_decoder_keeps_reasoning_when_enabled() {
        let events = decode_fixture(REASONING_SSE, CompatOptions::default());
        assert!(events.contains(&StreamEvent::ReasoningDelta {
            text: "Let me ".to_owned()
        }));
        assert!(events.contains(&StreamEvent::TextDelta {
            text: "Answer".to_owned()
        }));
    }

    #[test]
    fn compat_decoder_drops_reasoning_when_disabled() {
        let options = CompatOptions {
            reasoning_content_as_reasoning: false,
            ..CompatOptions::default()
        };
        let events = decode_fixture(REASONING_SSE, options);
        assert!(
            events
                .iter()
                .all(|event| !matches!(event, StreamEvent::ReasoningDelta { .. })),
            "reasoning must be dropped: {events:?}"
        );
        assert!(events.contains(&StreamEvent::TextDelta {
            text: "Answer".to_owned()
        }));
        assert!(events.contains(&StreamEvent::Finished {
            stop_reason: "stop".to_owned()
        }));
    }

    #[test]
    fn compat_decoder_still_accumulates_tool_calls() {
        let events = decode_fixture(TOOL_CALLS_SSE, CompatOptions::default());
        let complete: Vec<&StreamEvent> = events
            .iter()
            .filter(|event| matches!(event, StreamEvent::ToolCallComplete { .. }))
            .collect();
        assert_eq!(
            complete,
            vec![
                &StreamEvent::ToolCallComplete {
                    index: 0,
                    id: "call_abc".to_owned(),
                    name: "get_weather".to_owned(),
                    args: json!({ "city": "Paris" }),
                },
                &StreamEvent::ToolCallComplete {
                    index: 1,
                    id: "call_def".to_owned(),
                    name: "get_time".to_owned(),
                    args: json!({ "tz": "UTC" }),
                },
            ]
        );
    }

    #[test]
    fn decode_compat_chunk_drops_reasoning_without_state() {
        let frame = SseFrame {
            event: None,
            data: json!({
                "choices": [{
                    "index": 0,
                    "delta": { "reasoning_content": "hmm", "content": "hi" }
                }]
            })
            .to_string(),
            id: None,
        };
        let options = CompatOptions {
            reasoning_content_as_reasoning: false,
            ..CompatOptions::default()
        };
        assert_eq!(
            decode_compat_chunk(&frame, &options).unwrap(),
            vec![StreamEvent::TextDelta {
                text: "hi".to_owned()
            }]
        );
        assert_eq!(
            decode_compat_chunk(&frame, &CompatOptions::default()).unwrap(),
            vec![
                StreamEvent::ReasoningDelta {
                    text: "hmm".to_owned()
                },
                StreamEvent::TextDelta {
                    text: "hi".to_owned()
                },
            ]
        );
    }

    #[test]
    fn profiles_resolve_capabilities_for_known_models() {
        let llama = CapabilitiesProfile::Ollama.capabilities("llama3.1:8b");
        assert!(llama.tools);
        assert!(!llama.prompt_cache, "Ollama never claims prompt caching");
        assert_eq!(llama.max_context_tokens, 128_000);

        let vllm_qwen = CapabilitiesProfile::Vllm.capabilities("Qwen/Qwen2.5-7B-Instruct");
        assert!(vllm_qwen.tools);
        assert_eq!(vllm_qwen.max_context_tokens, 32_768);

        let openrouter =
            CapabilitiesProfile::OpenRouter.capabilities("anthropic/claude-sonnet-4-5");
        assert!(openrouter.tools && openrouter.vision && openrouter.reasoning);
        assert!(openrouter.prompt_cache);

        let deepseek = CapabilitiesProfile::DeepSeek.capabilities("deepseek-reasoner");
        assert!(deepseek.reasoning && !deepseek.tools);
    }

    #[test]
    fn profiles_fall_back_to_conservative_for_unknown_models() {
        for profile in [
            CapabilitiesProfile::Generic,
            CapabilitiesProfile::Vllm,
            CapabilitiesProfile::Ollama,
            CapabilitiesProfile::OpenRouter,
            CapabilitiesProfile::DeepSeek,
        ] {
            assert_eq!(
                profile.capabilities("totally-unknown-model"),
                ModelCapabilities::conservative(),
                "{profile:?}"
            );
        }
    }

    #[test]
    fn custom_profile_returns_its_capabilities_verbatim() {
        let caps = ModelCapabilities {
            tools: true,
            vision: false,
            reasoning: false,
            prompt_cache: false,
            max_context_tokens: 16_384,
            max_output_tokens: 2_048,
        };
        let profile = CapabilitiesProfile::Custom(caps);
        assert_eq!(profile.capabilities("anything"), caps);
        assert_eq!(profile.defaults(), CompatOptions::default());
    }

    #[test]
    fn profile_defaults_match_the_gateway_quirks() {
        let vllm = CapabilitiesProfile::Vllm.defaults();
        assert!(vllm.send_stream_options && vllm.supports_tool_choice);
        assert!(vllm.reasoning_content_as_reasoning);

        let ollama = CapabilitiesProfile::Ollama.defaults();
        assert!(!ollama.send_stream_options);
        assert!(!ollama.supports_tool_choice);
        assert!(ollama.reasoning_content_as_reasoning);

        let openrouter = CapabilitiesProfile::OpenRouter.defaults();
        assert!(openrouter.send_stream_options && openrouter.supports_tool_choice);

        let deepseek = CapabilitiesProfile::DeepSeek.defaults();
        assert!(deepseek.send_stream_options && deepseek.supports_tool_choice);
        assert!(deepseek.reasoning_content_as_reasoning);

        assert_eq!(
            CapabilitiesProfile::Generic.defaults(),
            CompatOptions::default()
        );
    }

    #[test]
    fn provider_exposes_profile_options_and_redacts_the_key() {
        let provider = OpenAiCompatProvider::new(
            "sk-test-0000",
            "https://gateway.invalid/v1/",
            CapabilitiesProfile::Ollama,
        )
        .with_tool_choice(true);

        assert_eq!(provider.name(), "openai-compat");
        assert_eq!(provider.base_url(), "https://gateway.invalid/v1");
        assert_eq!(provider.profile(), CapabilitiesProfile::Ollama);
        assert!(!provider.options().send_stream_options);
        assert!(provider.options().supports_tool_choice);

        let rendered = format!("{provider:?}");
        assert!(rendered.contains("<redacted>"));
        assert!(!rendered.contains("sk-test-0000"));

        let caps = provider.capabilities("llama3.1:8b");
        assert!(caps.tools && !caps.prompt_cache);
    }

    #[test]
    fn options_builders_override_the_profile_defaults() {
        let provider = OpenAiCompatProvider::new(
            "sk-test-0000",
            "https://gateway.invalid/v1",
            CapabilitiesProfile::Generic,
        )
        .with_send_stream_options(false)
        .with_reasoning_content_as_reasoning(false);
        let options = provider.options();
        assert!(!options.send_stream_options);
        assert!(!options.reasoning_content_as_reasoning);
        assert!(!options.supports_tool_choice);
    }
}
