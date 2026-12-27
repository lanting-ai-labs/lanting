//! Scripted, offline provider for runtime tests.
//!
//! [`MockProvider`] plays back a list of [`ScriptedTurn`]s as normalized
//! [`StreamEvent`]s, one script entry per `stream_chat` call. It never touches
//! the network, so agent/runtime tests can drive tool calls, reasoning and
//! usage accounting deterministically.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use async_trait::async_trait;
use futures_util::stream::unfold;
use serde_json::Value;

use crate::{
    ChatRequest, EmbedRequest, EventStream, ModelCapabilities, ModelProvider, ProviderError,
    StreamEvent,
};

/// Number of characters per emitted text/reasoning delta.
const CHUNK_CHARS: usize = 8;

/// One scripted assistant turn.
#[derive(Clone, Debug, PartialEq)]
pub enum ScriptedTurn {
    /// Emit visible assistant text (chunked into several `TextDelta`s).
    Text(String),
    /// Emit reasoning text (chunked into several `ReasoningDelta`s).
    Reasoning(String),
    /// Emit a tool call: one `ToolCallDelta` followed by `ToolCallComplete`.
    ToolCall {
        /// Tool name.
        name: String,
        /// Tool arguments.
        args: Value,
    },
    /// Emit token accounting for the turn.
    Usage {
        /// Prompt tokens consumed.
        input_tokens: u32,
        /// Completion tokens produced.
        output_tokens: u32,
    },
}

impl ScriptedTurn {
    /// Convenience constructor for [`ScriptedTurn::Text`].
    pub fn text(text: impl Into<String>) -> Self {
        Self::Text(text.into())
    }

    /// Convenience constructor for [`ScriptedTurn::Reasoning`].
    pub fn reasoning(text: impl Into<String>) -> Self {
        Self::Reasoning(text.into())
    }

    /// Convenience constructor for [`ScriptedTurn::ToolCall`].
    pub fn tool_call(name: impl Into<String>, args: Value) -> Self {
        Self::ToolCall {
            name: name.into(),
            args,
        }
    }
}

/// A provider that replays a fixed script instead of calling a model.
#[derive(Debug)]
pub struct MockProvider {
    turns: Vec<ScriptedTurn>,
    cursor: AtomicUsize,
    delay: Option<Duration>,
}

impl MockProvider {
    /// Creates a provider that plays `turns` in order, one per `stream_chat`.
    pub fn new(turns: Vec<ScriptedTurn>) -> Self {
        Self {
            turns,
            cursor: AtomicUsize::new(0),
            delay: None,
        }
    }

    /// Adds a small delay before every emitted event (useful to exercise
    /// cancellation and streaming UI paths).
    pub fn with_delay(mut self, delay: Duration) -> Self {
        self.delay = Some(delay);
        self
    }

    /// Number of script turns not yet consumed.
    pub fn remaining_turns(&self) -> usize {
        self.turns
            .len()
            .saturating_sub(self.cursor.load(Ordering::SeqCst))
    }

    fn next_turn(&self) -> Option<(usize, ScriptedTurn)> {
        let mut current = self.cursor.load(Ordering::SeqCst);
        loop {
            let turn = self.turns.get(current)?.clone();
            match self.cursor.compare_exchange_weak(
                current,
                current + 1,
                Ordering::SeqCst,
                Ordering::SeqCst,
            ) {
                Ok(_) => return Some((current, turn)),
                Err(actual) => current = actual,
            }
        }
    }
}

fn chunk_text(text: &str) -> Vec<String> {
    let mut chunks = Vec::new();
    let mut current = String::new();
    let mut count = 0usize;
    for ch in text.chars() {
        current.push(ch);
        count += 1;
        if count == CHUNK_CHARS {
            chunks.push(std::mem::take(&mut current));
            count = 0;
        }
    }
    if !current.is_empty() {
        chunks.push(current);
    }
    chunks
}

fn script_events(turn_index: usize, turn: &ScriptedTurn, model: &str) -> Vec<StreamEvent> {
    let mut events = vec![StreamEvent::Started {
        model: model.to_owned(),
    }];
    let stop_reason = match turn {
        ScriptedTurn::Text(text) => {
            events.extend(
                chunk_text(text)
                    .into_iter()
                    .map(|text| StreamEvent::TextDelta { text }),
            );
            "stop"
        }
        ScriptedTurn::Reasoning(text) => {
            events.extend(
                chunk_text(text)
                    .into_iter()
                    .map(|text| StreamEvent::ReasoningDelta { text }),
            );
            "stop"
        }
        ScriptedTurn::ToolCall { name, args } => {
            let id = format!("call_mock_{turn_index}");
            let args_delta = match args {
                Value::String(text) => text.clone(),
                other => other.to_string(),
            };
            events.push(StreamEvent::ToolCallDelta {
                index: 0,
                id: Some(id.clone()),
                name: Some(name.clone()),
                args_delta,
            });
            events.push(StreamEvent::ToolCallComplete {
                index: 0,
                id,
                name: name.clone(),
                args: args.clone(),
            });
            "tool_calls"
        }
        ScriptedTurn::Usage {
            input_tokens,
            output_tokens,
        } => {
            events.push(StreamEvent::Usage {
                input_tokens: *input_tokens,
                output_tokens: *output_tokens,
            });
            "stop"
        }
    };
    events.push(StreamEvent::Finished {
        stop_reason: stop_reason.to_owned(),
    });
    events
}

#[async_trait]
impl ModelProvider for MockProvider {
    fn name(&self) -> &'static str {
        "mock"
    }

    fn capabilities(&self, _model: &str) -> ModelCapabilities {
        ModelCapabilities {
            tools: true,
            vision: true,
            reasoning: true,
            prompt_cache: false,
            max_context_tokens: 128_000,
            max_output_tokens: 8_192,
        }
    }

    /// Emits the next scripted turn as a stream of normalized events.
    ///
    /// Returns [`ProviderError::Unsupported`] once the script is exhausted, so
    /// a runtime that loops past its script fails loudly instead of spinning on
    /// empty turns.
    async fn stream_chat(&self, req: ChatRequest) -> Result<EventStream, ProviderError> {
        let (turn_index, turn) = self
            .next_turn()
            .ok_or_else(|| ProviderError::Unsupported("mock script exhausted".to_owned()))?;
        let events = script_events(turn_index, &turn, &req.model);
        let delay = self.delay;

        let stream = unfold(
            (events.into_iter(), delay),
            |(mut events, delay)| async move {
                let event = events.next()?;
                if let Some(delay) = delay {
                    tokio::time::sleep(delay).await;
                }
                Some((Ok(event), (events, delay)))
            },
        );
        Ok(Box::pin(stream))
    }

    async fn embed(&self, _req: EmbedRequest) -> Result<Vec<Vec<f32>>, ProviderError> {
        Err(ProviderError::Unsupported(
            "mock provider does not implement embeddings".to_owned(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures_util::StreamExt;
    use serde_json::json;

    fn request(model: &str) -> ChatRequest {
        ChatRequest {
            model: model.to_owned(),
            system: None,
            messages: Vec::new(),
            tools: Vec::new(),
            max_output_tokens: None,
            temperature: None,
            reasoning_effort: None,
        }
    }

    async fn collect(provider: &MockProvider, model: &str) -> Vec<StreamEvent> {
        let mut stream = provider.stream_chat(request(model)).await.unwrap();
        let mut events = Vec::new();
        while let Some(event) = stream.next().await {
            events.push(event.unwrap());
        }
        events
    }

    #[tokio::test]
    async fn text_script_streams_chunked_deltas() {
        let provider = MockProvider::new(vec![ScriptedTurn::text("hello wonderful world")]);
        let events = collect(&provider, "mock-model").await;

        assert_eq!(
            events,
            vec![
                StreamEvent::Started {
                    model: "mock-model".to_owned()
                },
                StreamEvent::TextDelta {
                    text: "hello wo".to_owned()
                },
                StreamEvent::TextDelta {
                    text: "nderful ".to_owned()
                },
                StreamEvent::TextDelta {
                    text: "world".to_owned()
                },
                StreamEvent::Finished {
                    stop_reason: "stop".to_owned()
                },
            ]
        );
        assert_eq!(provider.name(), "mock");
        assert_eq!(provider.remaining_turns(), 0);
    }

    #[tokio::test]
    async fn tool_call_script_emits_delta_and_complete() {
        let provider = MockProvider::new(vec![ScriptedTurn::tool_call(
            "shell",
            json!({ "cmd": "ls" }),
        )]);
        let events = collect(&provider, "mock-model").await;

        assert_eq!(
            events,
            vec![
                StreamEvent::Started {
                    model: "mock-model".to_owned()
                },
                StreamEvent::ToolCallDelta {
                    index: 0,
                    id: Some("call_mock_0".to_owned()),
                    name: Some("shell".to_owned()),
                    args_delta: "{\"cmd\":\"ls\"}".to_owned(),
                },
                StreamEvent::ToolCallComplete {
                    index: 0,
                    id: "call_mock_0".to_owned(),
                    name: "shell".to_owned(),
                    args: json!({ "cmd": "ls" }),
                },
                StreamEvent::Finished {
                    stop_reason: "tool_calls".to_owned()
                },
            ]
        );
    }

    #[tokio::test]
    async fn reasoning_and_usage_turns_are_supported() {
        let provider = MockProvider::new(vec![
            ScriptedTurn::reasoning("think"),
            ScriptedTurn::Usage {
                input_tokens: 3,
                output_tokens: 4,
            },
        ]);

        let first = collect(&provider, "mock-model").await;
        assert!(first.contains(&StreamEvent::ReasoningDelta {
            text: "think".to_owned()
        }));
        assert_eq!(
            first.last(),
            Some(&StreamEvent::Finished {
                stop_reason: "stop".to_owned()
            })
        );

        let second = collect(&provider, "mock-model").await;
        assert!(second.contains(&StreamEvent::Usage {
            input_tokens: 3,
            output_tokens: 4
        }));
        assert_eq!(provider.remaining_turns(), 0);
    }

    #[tokio::test]
    async fn exhausted_script_returns_unsupported() {
        let provider = MockProvider::new(vec![ScriptedTurn::text("only once")]);
        let _ = collect(&provider, "mock-model").await;

        match provider.stream_chat(request("mock-model")).await {
            Err(ProviderError::Unsupported(message)) => {
                assert!(message.contains("exhausted"));
            }
            Err(other) => panic!("expected unsupported error, got {other:?}"),
            Ok(_) => panic!("expected unsupported error"),
        }
    }

    #[tokio::test]
    async fn embed_is_unsupported() {
        let provider = MockProvider::new(Vec::new());
        let result = provider
            .embed(EmbedRequest {
                model: "mock-embed".to_owned(),
                input: vec!["hi".to_owned()],
            })
            .await;
        assert!(matches!(result, Err(ProviderError::Unsupported(_))));
        assert!(provider.capabilities("any").tools);
    }
}
