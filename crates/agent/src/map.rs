//! Pure translation functions between the provider vocabulary and the run
//! event vocabulary.
//!
//! Everything in this module is a plain function so the runtime's decisions can
//! be unit tested without a database, a network or a clock.

use lanting_provider::{ChatMessage, ChatRequest, StreamEvent, ToolSpec};
use lanting_types::{Part, Role, RunEventKind};

/// Translates one normalized [`StreamEvent`] into the [`RunEventKind`] that is
/// stored in `run_events` and pushed to the client.
///
/// `Started`, `Finished` and `ToolCallDelta` carry no information the run event
/// log needs — `run_started` is emitted by the executor before the stream
/// starts, the tool call is emitted once it is complete, and the end of the
/// stream is turned into `run_completed` / `run_error` — so they map to `None`.
pub fn map_stream_event(event: StreamEvent) -> Option<RunEventKind> {
    match event {
        StreamEvent::TextDelta { text } => Some(RunEventKind::MessageDelta { text }),
        StreamEvent::ReasoningDelta { text } => Some(RunEventKind::ReasoningDelta { text }),
        StreamEvent::ToolCallComplete { id, name, args, .. } => {
            Some(RunEventKind::ToolCall { id, name, args })
        }
        StreamEvent::Usage {
            input_tokens,
            output_tokens,
        } => Some(RunEventKind::Usage {
            input_tokens,
            output_tokens,
        }),
        StreamEvent::Started { .. }
        | StreamEvent::Finished { .. }
        | StreamEvent::ToolCallDelta { .. } => None,
    }
}

/// Folds a run's event stream into the ordered [`Part`]s of the final message.
///
/// Adjacent `MessageDelta`s collapse into one [`Part::Text`] and adjacent
/// `ReasoningDelta`s into one [`Part::Reasoning`]; a tool call becomes its own
/// [`Part::ToolCall`], which also ends the current text/reasoning run. Events
/// without content (lifecycle, usage) are ignored.
pub fn fold_parts(events: &[RunEventKind]) -> Vec<Part> {
    let mut parts: Vec<Part> = Vec::new();

    for event in events {
        match event {
            RunEventKind::MessageDelta { text } => append_text(&mut parts, text, false),
            RunEventKind::ReasoningDelta { text } => append_text(&mut parts, text, true),
            RunEventKind::ToolCall { id, name, args } => parts.push(Part::ToolCall {
                id: id.clone(),
                name: name.clone(),
                args: args.clone(),
            }),
            RunEventKind::ToolResult {
                id,
                content,
                is_error,
            } => parts.push(Part::ToolResult {
                id: id.clone(),
                content: content.clone(),
                is_error: *is_error,
            }),
            _ => {}
        }
    }

    parts
}

fn append_text(parts: &mut Vec<Part>, delta: &str, reasoning: bool) {
    if delta.is_empty() {
        return;
    }

    match (parts.last_mut(), reasoning) {
        (Some(Part::Text { text }), false) => text.push_str(delta),
        (Some(Part::Reasoning { text }), true) => text.push_str(delta),
        _ if reasoning => parts.push(Part::Reasoning {
            text: delta.to_owned(),
        }),
        _ => parts.push(Part::Text {
            text: delta.to_owned(),
        }),
    }
}

/// Everything the executor knows about the conversation before it calls the
/// model.
///
/// M0 only needs a system prompt, the history of the session and the input of
/// this turn; tools, budgets and retrieval are added in later milestones.
#[derive(Clone, Debug, PartialEq)]
pub struct SessionContext {
    /// Model identifier the run executes against.
    pub model: String,
    /// Optional system prompt, hoisted out of the message list.
    pub system: Option<String>,
    /// Earlier turns of the session, oldest first.
    pub history: Vec<ChatMessage>,
    /// Content parts of the user message that started this run.
    pub input: Vec<Part>,
    /// Tools advertised for this request.
    pub tools: Vec<ToolSpec>,
    /// How much reasoning effort the model should spend, when set.
    pub reasoning_effort: Option<lanting_provider::ReasoningEffort>,
}

/// Assembles the [`ChatRequest`] for one turn: system prompt, history, input.
pub fn build_chat_request(context: SessionContext) -> ChatRequest {
    let mut messages = context.history;
    if !context.input.is_empty() {
        messages.push(ChatMessage::new(Role::User, context.input));
    }

    ChatRequest {
        model: context.model,
        system: context.system,
        messages,
        tools: context.tools,
        max_output_tokens: None,
        temperature: None,
        reasoning_effort: context.reasoning_effort,
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn stream_events_map_onto_run_event_kinds() {
        assert_eq!(
            map_stream_event(StreamEvent::TextDelta {
                text: "hi".to_owned()
            }),
            Some(RunEventKind::MessageDelta {
                text: "hi".to_owned()
            })
        );
        assert_eq!(
            map_stream_event(StreamEvent::ReasoningDelta {
                text: "hmm".to_owned()
            }),
            Some(RunEventKind::ReasoningDelta {
                text: "hmm".to_owned()
            })
        );
        assert_eq!(
            map_stream_event(StreamEvent::ToolCallComplete {
                index: 0,
                id: "call_1".to_owned(),
                name: "shell".to_owned(),
                args: json!({ "cmd": "ls" }),
            }),
            Some(RunEventKind::ToolCall {
                id: "call_1".to_owned(),
                name: "shell".to_owned(),
                args: json!({ "cmd": "ls" }),
            })
        );
        assert_eq!(
            map_stream_event(StreamEvent::Usage {
                input_tokens: 3,
                output_tokens: 4,
            }),
            Some(RunEventKind::Usage {
                input_tokens: 3,
                output_tokens: 4,
            })
        );
    }

    #[test]
    fn bookkeeping_stream_events_are_dropped() {
        assert_eq!(
            map_stream_event(StreamEvent::Started {
                model: "mock-model".to_owned()
            }),
            None
        );
        assert_eq!(
            map_stream_event(StreamEvent::Finished {
                stop_reason: "stop".to_owned()
            }),
            None
        );
        assert_eq!(
            map_stream_event(StreamEvent::ToolCallDelta {
                index: 0,
                id: Some("call_1".to_owned()),
                name: Some("shell".to_owned()),
                args_delta: "{".to_owned(),
            }),
            None
        );
    }

    #[test]
    fn fold_parts_merges_adjacent_text_and_reasoning() {
        let events = vec![
            RunEventKind::RunStarted {
                model: "mock-model".to_owned(),
            },
            RunEventKind::ReasoningDelta {
                text: "think ".to_owned(),
            },
            RunEventKind::ReasoningDelta {
                text: "harder".to_owned(),
            },
            RunEventKind::MessageDelta {
                text: "hello ".to_owned(),
            },
            RunEventKind::MessageDelta {
                text: "world".to_owned(),
            },
            RunEventKind::Usage {
                input_tokens: 1,
                output_tokens: 2,
            },
        ];

        assert_eq!(
            fold_parts(&events),
            vec![
                Part::Reasoning {
                    text: "think harder".to_owned()
                },
                Part::Text {
                    text: "hello world".to_owned()
                },
            ]
        );
    }

    #[test]
    fn fold_parts_starts_a_new_text_part_after_a_tool_call() {
        let events = vec![
            RunEventKind::MessageDelta {
                text: "before".to_owned(),
            },
            RunEventKind::ToolCall {
                id: "call_1".to_owned(),
                name: "shell".to_owned(),
                args: json!({ "cmd": "ls" }),
            },
            RunEventKind::ToolResult {
                id: "call_1".to_owned(),
                content: "total 0".to_owned(),
                is_error: false,
            },
            RunEventKind::MessageDelta {
                text: "after".to_owned(),
            },
        ];

        assert_eq!(
            fold_parts(&events),
            vec![
                Part::Text {
                    text: "before".to_owned()
                },
                Part::ToolCall {
                    id: "call_1".to_owned(),
                    name: "shell".to_owned(),
                    args: json!({ "cmd": "ls" }),
                },
                Part::ToolResult {
                    id: "call_1".to_owned(),
                    content: "total 0".to_owned(),
                    is_error: false,
                },
                Part::Text {
                    text: "after".to_owned()
                },
            ]
        );
    }

    #[test]
    fn fold_parts_ignores_empty_deltas_and_lifecycle_events() {
        let events = vec![
            RunEventKind::MessageDelta {
                text: String::new(),
            },
            RunEventKind::RunError {
                code: "cancelled".to_owned(),
                message: "cancelled".to_owned(),
            },
            RunEventKind::MessageDelta {
                text: "text".to_owned(),
            },
        ];

        assert_eq!(
            fold_parts(&events),
            vec![Part::Text {
                text: "text".to_owned()
            }]
        );
        assert!(fold_parts(&[]).is_empty());
    }

    #[test]
    fn build_chat_request_puts_system_first_and_input_last() {
        let history = vec![
            ChatMessage::new(
                Role::User,
                vec![Part::Text {
                    text: "hi".to_owned(),
                }],
            ),
            ChatMessage::new(
                Role::Assistant,
                vec![Part::Text {
                    text: "hello".to_owned(),
                }],
            ),
        ];
        let request = build_chat_request(SessionContext {
            model: "mock-model".to_owned(),
            system: Some("be brief".to_owned()),
            history: history.clone(),
            input: vec![Part::Text {
                text: "next".to_owned(),
            }],
            tools: Vec::new(),
            reasoning_effort: None,
        });

        assert_eq!(request.model, "mock-model");
        assert_eq!(request.system.as_deref(), Some("be brief"));
        assert_eq!(request.messages.len(), 3);
        assert_eq!(request.messages[0], history[0]);
        assert_eq!(request.messages[1], history[1]);
        assert_eq!(
            request.messages[2],
            ChatMessage::new(
                Role::User,
                vec![Part::Text {
                    text: "next".to_owned()
                }]
            )
        );
        assert!(request.tools.is_empty());
        assert_eq!(request.max_output_tokens, None);
        assert_eq!(request.temperature, None);
    }

    #[test]
    fn build_chat_request_skips_an_empty_input() {
        let request = build_chat_request(SessionContext {
            model: "mock-model".to_owned(),
            system: None,
            history: Vec::new(),
            input: Vec::new(),
            tools: Vec::new(),
            reasoning_effort: None,
        });

        assert!(request.messages.is_empty());
        assert_eq!(request.system, None);
    }

    #[test]
    fn build_chat_request_passes_reasoning_effort() {
        let request = build_chat_request(SessionContext {
            model: "o3".to_owned(),
            system: None,
            history: Vec::new(),
            input: Vec::new(),
            tools: Vec::new(),
            reasoning_effort: Some(lanting_provider::ReasoningEffort::High),
        });
        assert_eq!(
            request.reasoning_effort,
            Some(lanting_provider::ReasoningEffort::High)
        );
    }
}
