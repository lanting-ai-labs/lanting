//! The Server-Sent Events surface of `GET /runs/{id}/events`.
//!
//! The endpoint is the client's view of a run's event log (ADR 0003):
//!
//! * it first replays the events already stored in `run_events` with
//!   `seq > from_seq`, where `from_seq` is the larger of the `?from_seq=`
//!   query parameter and the `Last-Event-ID` header;
//! * it then tails the log: a Redis notification on `run:{run_id}` (or a 500 ms
//!   poll when Redis is not configured) triggers another read, and every event
//!   is deduplicated by `seq`;
//! * a `: keep-alive` comment is written every 15 s so proxies do not cut an
//!   idle stream;
//! * the stream ends after `run.completed` or `run.error`.
//!
//! Frame format (matching `apps/client/src/sse.ts`):
//!
//! ```text
//! id: <seq>
//! event: <dot.separated.name>
//! data: <json>
//!
//! ```
//!
//! The `data:` payload is the `lanting_types::RunEvent` envelope (`run_id`, `seq`,
//! `kind`, `created_at`); `normalizeRunEvent` in the client accepts it and
//! derives the dot named `type` from `kind.type`.

use std::convert::Infallible;
use std::sync::Arc;
use std::time::Duration;

use axum::body::Body;
use bytes::Bytes;
use futures_util::StreamExt;
use lanting_types::{RunEvent, RunEventKind, RunId, TenantId};
use tokio::sync::mpsc;
use tokio_stream::wrappers::ReceiverStream;

use crate::state::Backend;

/// How often an idle stream writes a `: keep-alive` comment.
pub const HEARTBEAT_INTERVAL: Duration = Duration::from_secs(15);
/// How often the stream polls the log when Redis is not available.
pub const POLL_INTERVAL: Duration = Duration::from_millis(500);
/// How many events one replay read returns.
pub const REPLAY_LIMIT: i64 = 200;
/// The comment frame sent as a heartbeat.
pub const HEARTBEAT_FRAME: &str = ": keep-alive\n\n";

/// The dot separated SSE event name of a run event kind.
///
/// The names match `normalizeRunEvent` in `apps/client/src/sse.ts`, which
/// derives them from the `RunEventKind` tag by replacing `_` with `.`.
pub const fn event_name(kind: &RunEventKind) -> &'static str {
    match kind {
        RunEventKind::RunStarted { .. } => "run.started",
        RunEventKind::MessageDelta { .. } => "message.delta",
        RunEventKind::ReasoningDelta { .. } => "reasoning.delta",
        RunEventKind::ToolCall { .. } => "tool.call",
        RunEventKind::ToolResult { .. } => "tool.result",
        RunEventKind::ComputerAttached { .. } => "computer.attached",
        RunEventKind::AgentHandoff { .. } => "agent.handoff",
        RunEventKind::SubrunStarted { .. } => "subrun.started",
        RunEventKind::SubrunFinished { .. } => "subrun.finished",
        RunEventKind::Usage { .. } => "usage",
        RunEventKind::RunCompleted { .. } => "run.completed",
        RunEventKind::RunError { .. } => "run.error",
        RunEventKind::ContextCompacted { .. } => "context.compacted",
    }
}

/// Whether a run event ends the stream.
pub const fn is_terminal(kind: &RunEventKind) -> bool {
    matches!(
        kind,
        RunEventKind::RunCompleted { .. } | RunEventKind::RunError { .. }
    )
}

/// Whether a stored event tag ends the stream.
fn is_terminal_tag(tag: &str) -> bool {
    matches!(tag, "run_completed" | "run_error")
}

/// Formats one SSE frame.
///
/// Every line of `data` becomes its own `data:` line, which is what the
/// client's parser joins back together with `\n`.
pub fn sse_frame(event: &str, id: Option<i64>, data: &str) -> String {
    let mut frame = String::with_capacity(data.len() + event.len() + 32);
    if let Some(id) = id {
        frame.push_str("id: ");
        frame.push_str(&id.to_string());
        frame.push('\n');
    }
    frame.push_str("event: ");
    frame.push_str(event);
    frame.push('\n');
    for line in data.split('\n') {
        frame.push_str("data: ");
        frame.push_str(line);
        frame.push('\n');
    }
    frame.push('\n');
    frame
}

/// Resolves the cursor a stream starts from.
///
/// The query parameter is what the client asks for; `Last-Event-ID` is what a
/// browser-style `EventSource` reconnect sends. Taking the larger of the two
/// guarantees that a reconnect never replays events the client already has and
/// never skips events it asked for.
pub fn resolve_from_seq(query: Option<i64>, last_event_id: Option<&str>) -> i64 {
    let from_query = query.unwrap_or(0).max(0);
    let from_header = last_event_id
        .and_then(|value| value.trim().parse::<i64>().ok())
        .unwrap_or(0)
        .max(0);

    from_query.max(from_header)
}

/// Formats one stored event row as an SSE frame.
///
/// A payload that no longer decodes into a [`RunEventKind`] (an event type
/// written by a newer build) is forwarded verbatim under a dot named event
/// instead of being dropped.
pub fn frame_for_row(row: &lanting_store::EventRow) -> String {
    let seq = row.seq.into_inner();

    match serde_json::from_value::<RunEventKind>(row.payload.clone()) {
        Ok(kind) => {
            let event = RunEvent {
                run_id: row.run_id,
                seq: row.seq,
                kind,
                created_at: row.created_at,
            };
            let data = serde_json::to_string(&event).unwrap_or_else(|_| "{}".to_owned());
            sse_frame(event_name(&event.kind), Some(seq), &data)
        }
        Err(_) => {
            let name = row.kind.replace('_', ".");
            let data = serde_json::to_string(&row.payload).unwrap_or_else(|_| "{}".to_owned());
            sse_frame(&name, Some(seq), &data)
        }
    }
}

/// Builds the SSE body of `GET /runs/{id}/events`.
///
/// The replay and tailing happen in a spawned task so the response can be
/// returned immediately; dropping the body (the client disconnected) closes the
/// channel and ends the task.
pub fn event_stream(
    backend: Arc<dyn Backend>,
    redis: Option<redis::Client>,
    tenant_id: TenantId,
    run_id: RunId,
    from_seq: i64,
) -> Body {
    let (tx, rx) = mpsc::channel::<Result<Bytes, Infallible>>(64);

    tokio::spawn(async move {
        stream_run_events(backend, redis, tenant_id, run_id, from_seq, tx).await;
    });

    Body::from_stream(ReceiverStream::new(rx))
}

async fn stream_run_events(
    backend: Arc<dyn Backend>,
    redis: Option<redis::Client>,
    tenant_id: TenantId,
    run_id: RunId,
    from_seq: i64,
    tx: mpsc::Sender<Result<Bytes, Infallible>>,
) {
    let mut last_seq = from_seq;

    // Subscribe before the first replay so an event that lands between the
    // replay and the subscription still wakes the stream up.
    let (wake_tx, mut wake_rx) = mpsc::channel::<()>(4);
    let mut live = match redis {
        Some(client) => {
            tokio::spawn(forward_redis(
                client,
                lanting_agent::event_channel(run_id),
                wake_tx,
            ));
            true
        }
        None => false,
    };

    let mut heartbeat = tokio::time::interval(HEARTBEAT_INTERVAL);
    heartbeat.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    heartbeat.tick().await;
    let mut poll = tokio::time::interval(POLL_INTERVAL);
    poll.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    poll.tick().await;

    loop {
        // Replay: read everything that is already stored after `last_seq`.
        loop {
            let rows = match backend
                .list_events(tenant_id, run_id, last_seq + 1, REPLAY_LIMIT)
                .await
            {
                Ok(rows) => rows,
                Err(err) => {
                    tracing::warn!(run_id = %run_id, error = %err, "could not read the run event log");
                    return;
                }
            };

            let fetched = rows.len();
            let mut terminal = false;
            for row in rows {
                let seq = row.seq.into_inner();
                if seq <= last_seq {
                    // Deduplicate: a notification and a poll can race.
                    continue;
                }
                last_seq = seq;
                if tx.send(Ok(Bytes::from(frame_for_row(&row)))).await.is_err() {
                    // The client went away.
                    return;
                }
                if is_terminal_tag(&row.kind) {
                    terminal = true;
                }
            }
            if terminal {
                return;
            }
            if fetched < REPLAY_LIMIT as usize {
                break;
            }
        }

        // Wait for a notification, a heartbeat or (without Redis) a poll.
        tokio::select! {
            _ = heartbeat.tick() => {
                if tx.send(Ok(Bytes::from_static(HEARTBEAT_FRAME.as_bytes()))).await.is_err() {
                    return;
                }
            }
            wake = wake_rx.recv(), if live => {
                if wake.is_none() {
                    // Redis went away: keep tailing by polling the log.
                    live = false;
                }
            }
            _ = poll.tick(), if !live => {}
        }
    }
}

/// Forwards one notification per Redis pub/sub message until either side goes
/// away.
async fn forward_redis(client: redis::Client, channel: String, wake: mpsc::Sender<()>) {
    let mut pubsub = match client.get_async_pubsub().await {
        Ok(pubsub) => pubsub,
        Err(err) => {
            tracing::warn!(channel = %channel, error = %err, "could not open a Redis pub/sub connection; falling back to polling");
            return;
        }
    };
    if let Err(err) = pubsub.subscribe(&channel).await {
        tracing::warn!(channel = %channel, error = %err, "could not subscribe to the run channel; falling back to polling");
        return;
    }

    let mut messages = Box::pin(pubsub.into_on_message());
    while messages.next().await.is_some() {
        if wake.send(()).await.is_err() {
            break;
        }
    }
}

/// Reads the `Last-Event-ID` header value.
pub fn last_event_id(headers: &axum::http::HeaderMap) -> Option<&str> {
    headers
        .get("last-event-id")
        .and_then(|value| value.to_str().ok())
}

#[cfg(test)]
mod tests {
    use chrono::DateTime;
    use lanting_types::{EventSeq, MessageId, RunEventKind};
    use serde_json::json;
    use uuid::Uuid;

    use super::*;

    fn row(seq: i64, kind: RunEventKind) -> lanting_store::EventRow {
        let payload = serde_json::to_value(&kind).unwrap();
        let tag = payload["type"].as_str().unwrap().to_owned();
        lanting_store::EventRow {
            id: seq,
            tenant_id: TenantId::new(Uuid::from_u128(1)),
            run_id: RunId::new(Uuid::from_u128(2)),
            seq: EventSeq::new(seq),
            kind: tag,
            payload,
            created_at: DateTime::from_timestamp(1_700_000_000, 0).unwrap(),
        }
    }

    #[test]
    fn a_frame_carries_id_event_and_data() {
        let frame = sse_frame("message.delta", Some(7), r#"{"type":"message.delta"}"#);
        assert_eq!(
            frame,
            "id: 7\nevent: message.delta\ndata: {\"type\":\"message.delta\"}\n\n"
        );
    }

    #[test]
    fn a_frame_without_an_id_omits_the_field() {
        assert_eq!(sse_frame("usage", None, "{}"), "event: usage\ndata: {}\n\n");
    }

    #[test]
    fn multi_line_data_becomes_one_data_line_per_line() {
        let frame = sse_frame("run.error", Some(3), "line one\nline two\n");
        assert_eq!(
            frame,
            "id: 3\nevent: run.error\ndata: line one\ndata: line two\ndata: \n\n"
        );
    }

    #[test]
    fn every_run_event_kind_has_a_dot_named_event() {
        let names: Vec<&str> = vec![
            event_name(&RunEventKind::RunStarted {
                model: "m".to_owned(),
            }),
            event_name(&RunEventKind::MessageDelta {
                text: "t".to_owned(),
            }),
            event_name(&RunEventKind::ReasoningDelta {
                text: "t".to_owned(),
            }),
            event_name(&RunEventKind::ToolCall {
                id: "i".to_owned(),
                name: "n".to_owned(),
                args: json!({}),
            }),
            event_name(&RunEventKind::ToolResult {
                id: "i".to_owned(),
                content: "c".to_owned(),
                is_error: false,
            }),
            event_name(&RunEventKind::ComputerAttached {
                computer_id: "c".to_owned(),
            }),
            event_name(&RunEventKind::AgentHandoff {
                from_agent: "a".to_owned(),
                to_agent: "b".to_owned(),
            }),
            event_name(&RunEventKind::SubrunStarted {
                run_id: RunId::new(Uuid::from_u128(9)),
            }),
            event_name(&RunEventKind::SubrunFinished {
                run_id: RunId::new(Uuid::from_u128(9)),
                status: lanting_types::RunStatus::Completed,
            }),
            event_name(&RunEventKind::Usage {
                input_tokens: 1,
                output_tokens: 2,
            }),
            event_name(&RunEventKind::RunCompleted {
                message_id: MessageId::new(Uuid::from_u128(3)),
            }),
            event_name(&RunEventKind::RunError {
                code: "c".to_owned(),
                message: "m".to_owned(),
            }),
            event_name(&RunEventKind::ContextCompacted {
                dropped_messages: 2,
                estimated_input_tokens: 100,
                available_input_tokens: 1000,
            }),
        ];

        assert_eq!(
            names,
            vec![
                "run.started",
                "message.delta",
                "reasoning.delta",
                "tool.call",
                "tool.result",
                "computer.attached",
                "agent.handoff",
                "subrun.started",
                "subrun.finished",
                "usage",
                "run.completed",
                "run.error",
                "context.compacted",
            ]
        );
        // The names are exactly the serde tags with `_` replaced by `.`.
        for (name, kind) in names.iter().zip([
            RunEventKind::RunStarted {
                model: "m".to_owned(),
            },
            RunEventKind::MessageDelta {
                text: "t".to_owned(),
            },
            RunEventKind::ReasoningDelta {
                text: "t".to_owned(),
            },
            RunEventKind::ToolCall {
                id: "i".to_owned(),
                name: "n".to_owned(),
                args: json!({}),
            },
            RunEventKind::ToolResult {
                id: "i".to_owned(),
                content: "c".to_owned(),
                is_error: false,
            },
            RunEventKind::ComputerAttached {
                computer_id: "c".to_owned(),
            },
            RunEventKind::AgentHandoff {
                from_agent: "a".to_owned(),
                to_agent: "b".to_owned(),
            },
            RunEventKind::SubrunStarted {
                run_id: RunId::new(Uuid::from_u128(9)),
            },
            RunEventKind::SubrunFinished {
                run_id: RunId::new(Uuid::from_u128(9)),
                status: lanting_types::RunStatus::Completed,
            },
            RunEventKind::Usage {
                input_tokens: 1,
                output_tokens: 2,
            },
            RunEventKind::RunCompleted {
                message_id: MessageId::new(Uuid::from_u128(3)),
            },
            RunEventKind::RunError {
                code: "c".to_owned(),
                message: "m".to_owned(),
            },
            RunEventKind::ContextCompacted {
                dropped_messages: 2,
                estimated_input_tokens: 100,
                available_input_tokens: 1000,
            },
        ]) {
            let payload = serde_json::to_value(&kind).unwrap();
            let tag = payload["type"].as_str().unwrap().replace('_', ".");
            assert_eq!(*name, tag);
        }
    }

    #[test]
    fn terminal_events_are_the_two_run_endings() {
        assert!(is_terminal(&RunEventKind::RunCompleted {
            message_id: MessageId::new(Uuid::from_u128(3)),
        }));
        assert!(is_terminal(&RunEventKind::RunError {
            code: "cancelled".to_owned(),
            message: "cancelled".to_owned(),
        }));
        assert!(!is_terminal(&RunEventKind::MessageDelta {
            text: "still going".to_owned(),
        }));
        assert!(!is_terminal(&RunEventKind::Usage {
            input_tokens: 1,
            output_tokens: 2,
        }));
        assert!(is_terminal_tag("run_completed"));
        assert!(is_terminal_tag("run_error"));
        assert!(!is_terminal_tag("message_delta"));
    }

    #[test]
    fn from_seq_takes_the_larger_of_query_and_last_event_id() {
        assert_eq!(resolve_from_seq(None, None), 0);
        assert_eq!(resolve_from_seq(Some(5), None), 5);
        assert_eq!(resolve_from_seq(None, Some("9")), 9);
        assert_eq!(resolve_from_seq(Some(5), Some("9")), 9);
        assert_eq!(resolve_from_seq(Some(9), Some("5")), 9);
    }

    #[test]
    fn from_seq_ignores_garbage_and_clamps_negatives() {
        assert_eq!(resolve_from_seq(Some(-3), None), 0);
        assert_eq!(resolve_from_seq(Some(4), Some("not-a-number")), 4);
        assert_eq!(resolve_from_seq(None, Some(" 12 ")), 12);
        assert_eq!(resolve_from_seq(Some(-1), Some("-5")), 0);
    }

    #[test]
    fn a_stored_row_becomes_a_frame_with_the_dot_named_event() {
        let row = row(
            2,
            RunEventKind::MessageDelta {
                text: "hi".to_owned(),
            },
        );
        let frame = frame_for_row(&row);

        assert!(frame.starts_with("id: 2\nevent: message.delta\ndata: "));
        assert!(frame.ends_with("\n\n"));
        let data = frame
            .lines()
            .find_map(|line| line.strip_prefix("data: "))
            .unwrap();
        let value: serde_json::Value = serde_json::from_str(data).unwrap();
        assert_eq!(value["seq"], json!(2));
        assert_eq!(
            value["run_id"],
            json!("00000000-0000-0000-0000-000000000002")
        );
        assert_eq!(
            value["kind"],
            json!({ "type": "message_delta", "text": "hi" })
        );
    }

    #[test]
    fn an_unknown_payload_is_forwarded_instead_of_dropped() {
        let mut row = row(
            4,
            RunEventKind::Usage {
                input_tokens: 1,
                output_tokens: 2,
            },
        );
        row.kind = "future_event".to_owned();
        row.payload = json!({ "type": "future_event", "value": 1 });

        let frame = frame_for_row(&row);
        assert!(frame.starts_with("id: 4\nevent: future.event\ndata: "));
        assert!(frame.contains("\"value\":1"));
    }
}
