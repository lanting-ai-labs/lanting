/**
 * The frames the gateway really sends, copied verbatim from the wire-format
 * assertion in `crates/gateway/src/tests.rs`
 * (`the_event_stream_replays_history_and_ends_on_a_terminal_event`).
 *
 * The client tests run on these instead of hand-written dot-named payloads, so
 * a drift between the Rust envelope (`run_id` / `seq` / `kind` / `created_at`)
 * and `normalizeRunEvent` shows up here.
 */
export const SESSION_ID = "00000000-0000-0000-0000-00000000000c";
export const RUN_ID = "00000000-0000-0000-0000-00000000000d";
export const MESSAGE_ID = "00000000-0000-0000-0000-000000000055";

/** `id: 1` — `run_started` inside the `types::RunEvent` envelope. */
export const RUN_STARTED_FRAME =
  "id: 1\nevent: run.started\ndata: " +
  '{"run_id":"00000000-0000-0000-0000-00000000000d","seq":1,"kind":{"type":"run_started","model":"mock-model"},"created_at":"2023-11-14T22:13:20Z"}' +
  "\n\n";

/** `id: 2` — the first `message_delta` of the reply. */
export const MESSAGE_DELTA_FRAME =
  "id: 2\nevent: message.delta\ndata: " +
  '{"run_id":"00000000-0000-0000-0000-00000000000d","seq":2,"kind":{"type":"message_delta","text":"hello"},"created_at":"2023-11-14T22:13:20Z"}' +
  "\n\n";

/** `id: 3` — `run_completed`, carrying the id of the produced message. */
export const RUN_COMPLETED_FRAME =
  "id: 3\nevent: run.completed\ndata: " +
  '{"run_id":"00000000-0000-0000-0000-00000000000d","seq":3,"kind":{"type":"run_completed","message_id":"00000000-0000-0000-0000-000000000055"},"created_at":"2023-11-14T22:13:20Z"}' +
  "\n\n";

/** The three pinned frames as one body, exactly as the gateway writes them. */
export const COMPLETED_RUN_FRAMES =
  RUN_STARTED_FRAME + MESSAGE_DELTA_FRAME + RUN_COMPLETED_FRAME;

/**
 * A `tool_result` in the same envelope, with `is_error` set: the gateway emits
 * `RunEventKind::ToolResult { id, content, is_error }` as `event: tool.result`.
 */
export const FAILED_TOOL_RESULT_FRAME =
  "id: 2\nevent: tool.result\ndata: " +
  '{"run_id":"00000000-0000-0000-0000-00000000000d","seq":2,"kind":{"type":"tool_result","id":"call_1","content":"boom","is_error":true},"created_at":"2023-11-14T22:13:20Z"}' +
  "\n\n";

/** Older history was compacted before the model request. */
export const CONTEXT_COMPACTED_FRAME =
  "id: 2\nevent: context.compacted\ndata: " +
  '{"run_id":"00000000-0000-0000-0000-00000000000d","seq":2,"kind":{"type":"context_compacted","dropped_messages":6,"estimated_input_tokens":1200,"available_input_tokens":8192},"created_at":"2023-11-14T22:13:20Z"}' +
  "\n\n";

/** A `tool_call` that requires approval in the UI. */
export const TOOL_CALL_FRAME =
  "id: 2\nevent: tool.call\ndata: " +
  '{"run_id":"00000000-0000-0000-0000-00000000000d","seq":2,"kind":{"type":"tool_call","id":"call_1","name":"computer_exec","args":{"command":"pwd"}},"created_at":"2023-11-14T22:13:20Z"}' +
  "\n\n";
