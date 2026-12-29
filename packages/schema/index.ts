// Generated from crates/types by `cargo run -p lanting-types --bin export_types`.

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
