//! Shared domain types for the lanting platform.
//!
//! These types are the stable contract between crates: identifiers, chat
//! messages and run events. Serialization uses `snake_case` naming and an
//! internal `type` tag for enums with payloads, so the wire format stays flat
//! and forward compatible.

use std::fmt;
use std::str::FromStr;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// TypeScript mirror generated into `packages/schema/index.ts`.
pub const TYPESCRIPT_SCHEMA: &str = r#"// Generated from crates/types by `cargo run -p lanting-types --bin export_types`.

export type Uuid = string;
export type TenantId = Uuid;
export type SpaceId = Uuid;
export type UserId = Uuid;
export type ProjectId = Uuid;
export type SessionId = Uuid;
export type MessageId = Uuid;
export type RunId = Uuid;
export type StepId = Uuid;
export type EventSeq = number;

export type Role = "system" | "user" | "assistant" | "tool";

export type Part =
  | { type: "text"; text: string }
  | { type: "reasoning"; text: string }
  | { type: "tool_call"; id: string; name: string; args: unknown }
  | { type: "tool_result"; id: string; content: string; is_error: boolean }
  | { type: "image"; url: string }
  | { type: "video"; url: string }
  | { type: "file"; name: string; url: string; mime: string }
  | { type: "attachment"; name: string; mime: string; text: string };

export type RunStatus =
  | "queued"
  | "streaming"
  | "tool_call"
  | "waiting_approval"
  | "completed"
  | "failed"
  | "cancelled";

export type RunEventKind =
  | { type: "run_started"; model: string }
  | { type: "message_delta"; text: string }
  | { type: "reasoning_delta"; text: string }
  | { type: "tool_call"; id: string; name: string; args: unknown }
  | { type: "tool_result"; id: string; content: string; is_error: boolean }
  | { type: "computer_attached"; computer_id: string }
  | { type: "agent_handoff"; from_agent: string; to_agent: string }
  | { type: "subrun_started"; run_id: RunId }
  | { type: "subrun_finished"; run_id: RunId; status: RunStatus }
  | { type: "usage"; input_tokens: number; output_tokens: number }
  | { type: "run_completed"; message_id: MessageId }
  | { type: "run_error"; code: string; message: string }
  | {
      type: "context_compacted";
      dropped_messages: number;
      estimated_input_tokens: number;
      available_input_tokens: number;
    };

export interface RunEvent {
  run_id: RunId;
  seq: EventSeq;
  kind: RunEventKind;
  created_at: string;
}

export interface Message {
  id: MessageId;
  session_id: SessionId;
  role: Role;
  parts: Part[];
  run_id: RunId | null;
  created_at: string;
}
"#;

/// Declares a `Uuid` newtype with the conversions the platform relies on.
macro_rules! uuid_newtype {
    ($(#[$meta:meta])* $name:ident) => {
        $(#[$meta])*
        #[derive(
            Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize,
        )]
        #[serde(transparent)]
        pub struct $name(pub Uuid);

        impl $name {
            /// Wraps a raw [`Uuid`].
            pub const fn new(id: Uuid) -> Self {
                Self(id)
            }

            /// Returns the underlying [`Uuid`].
            pub const fn into_inner(self) -> Uuid {
                self.0
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                fmt::Display::fmt(&self.0, f)
            }
        }

        impl FromStr for $name {
            type Err = uuid::Error;

            fn from_str(s: &str) -> Result<Self, Self::Err> {
                Uuid::from_str(s).map(Self)
            }
        }

        impl From<Uuid> for $name {
            fn from(id: Uuid) -> Self {
                Self(id)
            }
        }

        impl From<$name> for Uuid {
            fn from(id: $name) -> Self {
                id.0
            }
        }
    };
}

uuid_newtype!(
    /// Identifies a tenant (organisation) in the multi-tenant platform.
    TenantId
);
uuid_newtype!(
    /// Identifies a collaboration space inside a tenant.
    SpaceId
);
uuid_newtype!(
    /// Identifies a user account.
    UserId
);
uuid_newtype!(
    /// Identifies a project (workspace of sessions, files and agents).
    ProjectId
);
uuid_newtype!(
    /// Identifies a conversation session.
    SessionId
);
uuid_newtype!(
    /// Identifies a single chat message.
    MessageId
);
uuid_newtype!(
    /// Identifies an agent run (a single assistant turn execution).
    RunId
);
uuid_newtype!(
    /// Identifies one step inside a run.
    StepId
);

/// Monotonic per-run event sequence number.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct EventSeq(pub i64);

impl EventSeq {
    /// Wraps a raw sequence number.
    pub const fn new(value: i64) -> Self {
        Self(value)
    }

    /// Returns the raw sequence number.
    pub const fn into_inner(self) -> i64 {
        self.0
    }
}

impl fmt::Display for EventSeq {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(&self.0, f)
    }
}

impl FromStr for EventSeq {
    type Err = std::num::ParseIntError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        i64::from_str(s).map(Self)
    }
}

impl From<i64> for EventSeq {
    fn from(value: i64) -> Self {
        Self(value)
    }
}

impl From<EventSeq> for i64 {
    fn from(seq: EventSeq) -> Self {
        seq.0
    }
}

/// Who authored a [`Message`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    /// Platform or agent instructions.
    System,
    /// Human input.
    User,
    /// Model output.
    Assistant,
    /// Output of a tool invocation.
    Tool,
}

/// A piece of message content.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Part {
    /// Plain text.
    Text {
        /// The text body.
        text: String,
    },
    /// Model reasoning / thinking text.
    Reasoning {
        /// The reasoning body.
        text: String,
    },
    /// A request to invoke a tool.
    ToolCall {
        /// Tool call identifier used to match the result.
        id: String,
        /// Tool name.
        name: String,
        /// Tool arguments as JSON.
        args: serde_json::Value,
    },
    /// The result of a tool invocation.
    ToolResult {
        /// Tool call identifier this result belongs to.
        id: String,
        /// Tool output.
        content: String,
        /// Whether the tool reported a failure.
        is_error: bool,
    },
    /// An image reference.
    Image {
        /// URL of the image.
        url: String,
    },
    /// A generated video reference.
    Video {
        /// URL of the video.
        url: String,
    },
    /// A generic file reference.
    File {
        /// File name.
        name: String,
        /// URL of the file.
        url: String,
        /// MIME type of the file.
        mime: String,
    },
    /// Text extracted from a file attached directly to a chat turn.
    Attachment {
        /// Original file name.
        name: String,
        /// MIME type reported by the picker or client.
        mime: String,
        /// UTF-8 text content made available to the model.
        text: String,
    },
}

/// Lifecycle state of a run.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RunStatus {
    /// Accepted but not started.
    Queued,
    /// Streaming model output.
    Streaming,
    /// Executing a tool call.
    ToolCall,
    /// Blocked on a human approval decision.
    WaitingApproval,
    /// Finished successfully.
    Completed,
    /// Finished with an error.
    Failed,
    /// Cancelled by a user or the system.
    Cancelled,
}

/// The payload of a [`RunEvent`].
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum RunEventKind {
    /// The run started against the given model.
    RunStarted {
        /// Model identifier.
        model: String,
    },
    /// A chunk of assistant text.
    MessageDelta {
        /// Delta text.
        text: String,
    },
    /// A chunk of reasoning text.
    ReasoningDelta {
        /// Delta text.
        text: String,
    },
    /// A tool call was requested.
    ToolCall {
        /// Tool call identifier.
        id: String,
        /// Tool name.
        name: String,
        /// Tool arguments as JSON.
        args: serde_json::Value,
    },
    /// A tool call finished.
    ToolResult {
        /// Tool call identifier.
        id: String,
        /// Tool output.
        content: String,
        /// Whether the tool reported a failure.
        is_error: bool,
    },
    /// A remote computer was attached to the run.
    ComputerAttached {
        /// Identifier of the attached computer.
        computer_id: String,
    },
    /// Control was handed to another agent.
    AgentHandoff {
        /// Agent handing over.
        from_agent: String,
        /// Agent taking over.
        to_agent: String,
    },
    /// A sub-run was started.
    SubrunStarted {
        /// Identifier of the sub-run.
        run_id: RunId,
    },
    /// A sub-run finished.
    SubrunFinished {
        /// Identifier of the sub-run.
        run_id: RunId,
        /// Final status of the sub-run.
        status: RunStatus,
    },
    /// Token usage accounting.
    Usage {
        /// Prompt tokens consumed.
        input_tokens: u32,
        /// Completion tokens produced.
        output_tokens: u32,
    },
    /// The run completed and produced a message.
    RunCompleted {
        /// Identifier of the produced message.
        message_id: MessageId,
    },
    /// The run failed.
    RunError {
        /// Stable machine readable error code.
        code: String,
        /// Human readable error message.
        message: String,
    },
    /// Older messages were omitted to keep the request inside the model window.
    ContextCompacted {
        /// Number of older messages omitted from this request.
        dropped_messages: u32,
        /// Estimated prompt tokens after compaction.
        estimated_input_tokens: u32,
        /// Prompt token budget available for the selected model.
        available_input_tokens: u32,
    },
}

/// A single event emitted while a run is executing.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RunEvent {
    /// Run this event belongs to.
    pub run_id: RunId,
    /// Per-run monotonically increasing sequence number.
    pub seq: EventSeq,
    /// Event payload.
    pub kind: RunEventKind,
    /// Creation timestamp (UTC).
    pub created_at: DateTime<Utc>,
}

/// A chat message stored in a session.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Message {
    /// Message identifier.
    pub id: MessageId,
    /// Session the message belongs to.
    pub session_id: SessionId,
    /// Author role.
    pub role: Role,
    /// Ordered content parts.
    pub parts: Vec<Part>,
    /// Run that produced this message, when applicable.
    pub run_id: Option<RunId>,
    /// Creation timestamp (UTC).
    pub created_at: DateTime<Utc>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn uuid(n: u128) -> Uuid {
        Uuid::from_u128(n)
    }

    #[test]
    fn ids_display_and_parse_roundtrip() {
        let run_id = RunId::new(uuid(0x0123_4567_89ab_cdef_0123_4567_89ab_cdef));
        let rendered = run_id.to_string();
        assert_eq!(rendered, "01234567-89ab-cdef-0123-456789abcdef");
        assert_eq!(RunId::from_str(&rendered).unwrap(), run_id);

        let seq = EventSeq::new(42);
        assert_eq!(seq.to_string(), "42");
        assert_eq!(EventSeq::from_str("42").unwrap(), seq);
        assert_eq!(i64::from(seq), 42);
    }

    #[test]
    fn ids_serialize_transparently() {
        let message_id = MessageId::new(uuid(7));
        assert_eq!(
            serde_json::to_value(message_id).unwrap(),
            json!("00000000-0000-0000-0000-000000000007")
        );
        let parsed: MessageId =
            serde_json::from_value(json!("00000000-0000-0000-0000-000000000007")).unwrap();
        assert_eq!(parsed, message_id);
    }

    #[test]
    fn part_serde_roundtrip() {
        let parts = vec![
            Part::Text {
                text: "hello".to_owned(),
            },
            Part::Reasoning {
                text: "thinking".to_owned(),
            },
            Part::ToolCall {
                id: "call_1".to_owned(),
                name: "shell".to_owned(),
                args: json!({ "cmd": "ls -la" }),
            },
            Part::ToolResult {
                id: "call_1".to_owned(),
                content: "total 0".to_owned(),
                is_error: false,
            },
            Part::Image {
                url: "https://example.invalid/a.png".to_owned(),
            },
            Part::Video {
                url: "/media/abc".to_owned(),
            },
            Part::File {
                name: "report.pdf".to_owned(),
                url: "https://example.invalid/report.pdf".to_owned(),
                mime: "application/pdf".to_owned(),
            },
        ];

        for part in &parts {
            let encoded = serde_json::to_string(part).unwrap();
            let decoded: Part = serde_json::from_str(&encoded).unwrap();
            assert_eq!(&decoded, part, "roundtrip failed for {encoded}");
        }

        assert_eq!(
            serde_json::to_value(&parts[0]).unwrap(),
            json!({ "type": "text", "text": "hello" })
        );
        assert_eq!(
            serde_json::to_value(&parts[2]).unwrap(),
            json!({
                "type": "tool_call",
                "id": "call_1",
                "name": "shell",
                "args": { "cmd": "ls -la" }
            })
        );
    }

    #[test]
    fn run_event_kind_serde_roundtrip() {
        let kinds = vec![
            RunEventKind::RunStarted {
                model: "demo-model".to_owned(),
            },
            RunEventKind::MessageDelta {
                text: "hi".to_owned(),
            },
            RunEventKind::ReasoningDelta {
                text: "hmm".to_owned(),
            },
            RunEventKind::ToolCall {
                id: "call_1".to_owned(),
                name: "shell".to_owned(),
                args: json!({ "cmd": "pwd" }),
            },
            RunEventKind::ToolResult {
                id: "call_1".to_owned(),
                content: "output".to_owned(),
                is_error: false,
            },
            RunEventKind::ComputerAttached {
                computer_id: "computer_1".to_owned(),
            },
            RunEventKind::AgentHandoff {
                from_agent: "planner".to_owned(),
                to_agent: "coder".to_owned(),
            },
            RunEventKind::SubrunStarted {
                run_id: RunId::new(uuid(1)),
            },
            RunEventKind::SubrunFinished {
                run_id: RunId::new(uuid(1)),
                status: RunStatus::Completed,
            },
            RunEventKind::Usage {
                input_tokens: 10,
                output_tokens: 20,
            },
            RunEventKind::RunCompleted {
                message_id: MessageId::new(uuid(2)),
            },
            RunEventKind::RunError {
                code: "upstream_error".to_owned(),
                message: "boom".to_owned(),
            },
            RunEventKind::ContextCompacted {
                dropped_messages: 4,
                estimated_input_tokens: 1_200,
                available_input_tokens: 8_192,
            },
        ];

        for kind in &kinds {
            let encoded = serde_json::to_string(kind).unwrap();
            let decoded: RunEventKind = serde_json::from_str(&encoded).unwrap();
            assert_eq!(&decoded, kind, "roundtrip failed for {encoded}");
        }

        assert_eq!(
            serde_json::to_value(&kinds[0]).unwrap(),
            json!({ "type": "run_started", "model": "demo-model" })
        );
        assert_eq!(
            serde_json::to_value(&kinds[8]).unwrap(),
            json!({
                "type": "subrun_finished",
                "run_id": "00000000-0000-0000-0000-000000000001",
                "status": "completed"
            })
        );
    }

    #[test]
    fn run_event_roundtrip() {
        let event = RunEvent {
            run_id: RunId::new(uuid(3)),
            seq: EventSeq::new(1),
            kind: RunEventKind::Usage {
                input_tokens: 7,
                output_tokens: 9,
            },
            created_at: DateTime::from_timestamp(1_700_000_000, 0).unwrap(),
        };

        let encoded = serde_json::to_string(&event).unwrap();
        let decoded: RunEvent = serde_json::from_str(&encoded).unwrap();
        assert_eq!(decoded, event);
        assert_eq!(
            serde_json::to_value(&event).unwrap(),
            json!({
                "run_id": "00000000-0000-0000-0000-000000000003",
                "seq": 1,
                "kind": { "type": "usage", "input_tokens": 7, "output_tokens": 9 },
                "created_at": "2023-11-14T22:13:20Z"
            })
        );
    }

    #[test]
    fn message_roundtrip() {
        let message = Message {
            id: MessageId::new(uuid(4)),
            session_id: SessionId::new(uuid(5)),
            role: Role::Assistant,
            parts: vec![
                Part::Reasoning {
                    text: "step 1".to_owned(),
                },
                Part::Text {
                    text: "done".to_owned(),
                },
            ],
            run_id: Some(RunId::new(uuid(6))),
            created_at: DateTime::from_timestamp(1_700_000_100, 0).unwrap(),
        };

        let encoded = serde_json::to_string(&message).unwrap();
        let decoded: Message = serde_json::from_str(&encoded).unwrap();
        assert_eq!(decoded, message);

        let value = serde_json::to_value(&message).unwrap();
        assert_eq!(value["role"], json!("assistant"));
        assert_eq!(value["parts"][0]["type"], json!("reasoning"));
        assert_eq!(value["parts"][1]["type"], json!("text"));
    }

    #[test]
    fn checked_in_typescript_schema_matches_the_rust_contract() {
        assert_eq!(
            TYPESCRIPT_SCHEMA,
            include_str!("../../../packages/schema/index.ts")
        );
    }
}
