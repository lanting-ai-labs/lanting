//! Real-time collaborative editing of canvas artifacts over WebSocket.
//!
//! Each artifact is a room. Clients join with `GET /artifacts/{id}/collab`,
//! receive a `sync` frame with the current artifact and participants, and then
//! exchange `edit` / `presence` frames. Edits carry the `base_version` they
//! were made against; the server persists them through
//! `Backend::apply_artifact_edit`, which merges concurrent edits against
//! `artifact_versions`, and broadcasts the resulting `update` to the room.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use axum::extract::ws::{Message, WebSocket};
use futures_util::stream::SplitSink;
use futures_util::{SinkExt, StreamExt};
use lanting_auth::Principal;
use lanting_store::StoreError;
use lanting_types::UserId;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::sync::broadcast;
use uuid::Uuid;

use crate::routes::validate_artifact_fields;
use crate::state::{AppState, ArtifactCollabEdit, ArtifactView};

/// Colors assigned to participants, picked deterministically from their user id.
const PARTICIPANT_COLORS: [&str; 8] = [
    "#2563eb", "#db2777", "#059669", "#d97706", "#7c3aed", "#0891b2", "#dc2626", "#4d7c0f",
];
const MAX_PARTICIPANT_NAME_CHARS: usize = 48;
const MAX_CURSOR_LINE: u32 = 1_000_000;
const MAX_CURSOR_COLUMN: u32 = 1_000_000;

/// A participant in an artifact room.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Participant {
    /// Per-connection identifier assigned by the server.
    pub client_id: String,
    /// Authenticated user behind the connection.
    pub user_id: UserId,
    /// Display name shown to collaborators.
    pub name: String,
    /// Hex color for the participant's cursor and presence chip.
    pub color: String,
    /// Caret position in the shared editor, when reported.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cursor: Option<CursorPosition>,
    /// Whether the connection may send edits.
    pub can_write: bool,
}

/// A caret position in the shared editor (0-based line and UTF-16 column).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CursorPosition {
    /// Line index, from 0.
    pub line: u32,
    /// UTF-16 code units before the caret in its line.
    pub column: u32,
}

#[derive(Default)]
struct Room {
    sender: Option<broadcast::Sender<String>>,
    participants: HashMap<String, Participant>,
}

/// In-process fan-out hub for artifact collaboration rooms.
#[derive(Clone, Default)]
pub struct CollabHub {
    rooms: Arc<Mutex<HashMap<Uuid, Arc<Mutex<Room>>>>>,
}

impl CollabHub {
    /// Creates an empty hub.
    pub fn new() -> Self {
        Self::default()
    }

    fn room(&self, artifact_id: Uuid) -> Arc<Mutex<Room>> {
        let mut rooms = self.rooms.lock().unwrap_or_else(|err| err.into_inner());
        rooms
            .entry(artifact_id)
            .or_insert_with(|| {
                Arc::new(Mutex::new(Room {
                    sender: Some(broadcast::channel(256).0),
                    participants: HashMap::new(),
                }))
            })
            .clone()
    }

    fn handle(&self, artifact_id: Uuid) -> Option<Arc<Mutex<Room>>> {
        let rooms = self.rooms.lock().unwrap_or_else(|err| err.into_inner());
        rooms.get(&artifact_id).cloned()
    }

    fn join(
        &self,
        artifact_id: Uuid,
        participant: Participant,
    ) -> (Arc<Mutex<Room>>, broadcast::Receiver<String>) {
        let room = self.room(artifact_id);
        let rx = {
            let mut guard = room.lock().unwrap_or_else(|err| err.into_inner());
            let sender = guard
                .sender
                .get_or_insert_with(|| broadcast::channel(256).0);
            let rx = sender.subscribe();
            guard
                .participants
                .insert(participant.client_id.clone(), participant);
            rx
        };
        (room, rx)
    }

    fn leave(&self, artifact_id: Uuid, client_id: &str) -> Vec<Participant> {
        let Some(room) = self.handle(artifact_id) else {
            return Vec::new();
        };
        let mut guard = room.lock().unwrap_or_else(|err| err.into_inner());
        guard.participants.remove(client_id);
        sorted_participants(&guard)
    }

    fn participants(&self, artifact_id: Uuid) -> Vec<Participant> {
        let Some(room) = self.handle(artifact_id) else {
            return Vec::new();
        };
        let guard = room.lock().unwrap_or_else(|err| err.into_inner());
        sorted_participants(&guard)
    }

    fn set_name(&self, artifact_id: Uuid, client_id: &str, name: &str) -> Option<Vec<Participant>> {
        let room = self.handle(artifact_id)?;
        let mut guard = room.lock().unwrap_or_else(|err| err.into_inner());
        let participant = guard.participants.get_mut(client_id)?;
        participant.name = name.to_owned();
        Some(sorted_participants(&guard))
    }

    fn set_cursor(
        &self,
        artifact_id: Uuid,
        client_id: &str,
        cursor: Option<CursorPosition>,
    ) -> bool {
        let Some(room) = self.handle(artifact_id) else {
            return false;
        };
        let mut guard = room.lock().unwrap_or_else(|err| err.into_inner());
        let Some(participant) = guard.participants.get_mut(client_id) else {
            return false;
        };
        participant.cursor = cursor;
        true
    }

    fn broadcast(&self, artifact_id: Uuid, message: &Value) {
        let Some(room) = self.handle(artifact_id) else {
            return;
        };
        let guard = room.lock().unwrap_or_else(|err| err.into_inner());
        if let Some(sender) = &guard.sender {
            let _ = sender.send(message.to_string());
        }
    }
}

fn sorted_participants(room: &Room) -> Vec<Participant> {
    let mut list: Vec<Participant> = room.participants.values().cloned().collect();
    list.sort_by(|a, b| a.client_id.cmp(&b.client_id));
    list
}

/// Serves one collaborative artifact WebSocket connection.
pub async fn serve(
    socket: WebSocket,
    state: AppState,
    principal: Principal,
    artifact: ArtifactView,
    can_write: bool,
    hub: Arc<CollabHub>,
) {
    let artifact_id = artifact.id;
    let client_id = Uuid::new_v4().to_string();
    let participant = Participant {
        client_id: client_id.clone(),
        user_id: principal.user_id,
        name: default_name(principal.user_id),
        color: participant_color(principal.user_id),
        cursor: None,
        can_write,
    };
    let (_room, mut rx) = hub.join(artifact_id, participant);
    let participants = hub.participants(artifact_id);
    hub.broadcast(
        artifact_id,
        &json!({ "type": "participants", "participants": participants }),
    );

    let (mut sink, mut stream) = socket.split();
    let sync = json!({
        "type": "sync",
        "client_id": client_id,
        "artifact": artifact,
        "participants": participants,
        "can_write": can_write,
    });
    if send_json(&mut sink, &sync).await.is_err() {
        cleanup(&hub, artifact_id, &client_id);
        return;
    }

    loop {
        tokio::select! {
            incoming = stream.next() => {
                match incoming {
                    Some(Ok(Message::Text(text))) => {
                        if let Some(reply) = handle_client_frame(
                            &state,
                            principal,
                            artifact_id,
                            &client_id,
                            can_write,
                            &hub,
                            text.as_str(),
                        )
                        .await
                            && send_json(&mut sink, &reply).await.is_err()
                        {
                            break;
                        }
                    }
                    Some(Ok(Message::Ping(payload))) => {
                        if sink.send(Message::Pong(payload)).await.is_err() {
                            break;
                        }
                    }
                    Some(Ok(Message::Close(_))) | None => break,
                    Some(Err(_)) => break,
                    _ => {}
                }
            }
            outgoing = rx.recv() => {
                match outgoing {
                    Ok(text) => {
                        if sink.send(Message::Text(text.into())).await.is_err() {
                            break;
                        }
                    }
                    Err(broadcast::error::RecvError::Lagged(_)) => {
                        let refresh = json!({
                            "type": "participants",
                            "participants": hub.participants(artifact_id),
                        });
                        if send_json(&mut sink, &refresh).await.is_err() {
                            break;
                        }
                    }
                    Err(broadcast::error::RecvError::Closed) => break,
                }
            }
        }
    }

    cleanup(&hub, artifact_id, &client_id);
}

fn cleanup(hub: &CollabHub, artifact_id: Uuid, client_id: &str) {
    let remaining = hub.leave(artifact_id, client_id);
    hub.broadcast(
        artifact_id,
        &json!({ "type": "participants", "participants": remaining }),
    );
}

async fn send_json(
    sink: &mut SplitSink<WebSocket, Message>,
    value: &Value,
) -> Result<(), axum::Error> {
    sink.send(Message::Text(value.to_string().into())).await
}

async fn handle_client_frame(
    state: &AppState,
    principal: Principal,
    artifact_id: Uuid,
    client_id: &str,
    can_write: bool,
    hub: &CollabHub,
    text: &str,
) -> Option<Value> {
    let value: Value = match serde_json::from_str(text) {
        Ok(value) => value,
        Err(_) => return Some(error_frame("invalid_json", "frame is not valid JSON")),
    };
    match value
        .get("type")
        .and_then(Value::as_str)
        .unwrap_or_default()
    {
        "ping" => Some(json!({ "type": "pong" })),
        "hello" => {
            let name = value
                .get("name")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|name| {
                    !name.is_empty() && name.chars().count() <= MAX_PARTICIPANT_NAME_CHARS
                });
            if let Some(name) = name
                && let Some(participants) = hub.set_name(artifact_id, client_id, name)
            {
                hub.broadcast(
                    artifact_id,
                    &json!({ "type": "participants", "participants": participants }),
                );
            }
            None
        }
        "presence" => {
            let cursor = parse_cursor(value.get("cursor"));
            if hub.set_cursor(artifact_id, client_id, cursor) {
                hub.broadcast(
                    artifact_id,
                    &json!({
                        "type": "presence",
                        "client_id": client_id,
                        "cursor": cursor,
                    }),
                );
            }
            None
        }
        "edit" => {
            if !can_write {
                return Some(error_frame("forbidden", "role may not edit this artifact"));
            }
            let base_version = match value.get("base_version").and_then(Value::as_i64) {
                Some(version) if (0..=i64::from(i32::MAX)).contains(&version) => version as i32,
                _ => return Some(error_frame("invalid_edit", "base_version is required")),
            };
            let title = value
                .get("title")
                .and_then(Value::as_str)
                .map(str::to_owned);
            let language = value
                .get("language")
                .and_then(Value::as_str)
                .map(str::to_owned);
            let content = value
                .get("content")
                .and_then(Value::as_str)
                .map(str::to_owned);
            if title.is_none() && language.is_none() && content.is_none() {
                return Some(error_frame("invalid_edit", "edit has no fields"));
            }
            if let Err(err) =
                validate_artifact_fields(title.as_deref(), language.as_deref(), content.as_deref())
            {
                return Some(error_frame("invalid_edit", err.message));
            }
            let op_id = value
                .get("op_id")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned();
            match state
                .backend
                .apply_artifact_edit(
                    principal.tenant_id,
                    principal.space_id,
                    artifact_id,
                    principal.user_id,
                    ArtifactCollabEdit {
                        base_version,
                        title,
                        language,
                        content,
                    },
                )
                .await
            {
                Ok(result) => {
                    hub.broadcast(
                        artifact_id,
                        &json!({
                            "type": "update",
                            "artifact": result.artifact,
                            "author_client_id": client_id,
                            "op_id": op_id,
                            "overlapping": result.overlapping,
                        }),
                    );
                    None
                }
                Err(StoreError::NotFound { .. }) => {
                    Some(error_frame("not_found", "artifact no longer exists"))
                }
                Err(err) => {
                    tracing::warn!(artifact_id = %artifact_id, error = %err, "collaborative edit failed");
                    Some(error_frame("internal_error", "could not save the edit"))
                }
            }
        }
        other => Some(error_frame(
            "unknown_frame",
            format!("unknown frame type `{other}`"),
        )),
    }
}

fn parse_cursor(value: Option<&Value>) -> Option<CursorPosition> {
    let value = value?;
    if value.is_null() {
        return None;
    }
    let line = value.get("line").and_then(Value::as_u64)?;
    let column = value.get("column").and_then(Value::as_u64)?;
    Some(CursorPosition {
        line: u32::try_from(line)
            .unwrap_or(MAX_CURSOR_LINE)
            .min(MAX_CURSOR_LINE),
        column: u32::try_from(column)
            .unwrap_or(MAX_CURSOR_COLUMN)
            .min(MAX_CURSOR_COLUMN),
    })
}

fn error_frame(code: &str, message: impl Into<String>) -> Value {
    json!({ "type": "error", "code": code, "message": message.into() })
}

fn default_name(user_id: UserId) -> String {
    let id = user_id.to_string();
    format!("成员 {}", &id[..id.len().min(6)])
}

fn participant_color(user_id: UserId) -> String {
    let id = user_id.to_string();
    let hash = id.bytes().fold(0usize, |acc, byte| {
        acc.wrapping_mul(31).wrapping_add(usize::from(byte))
    });
    PARTICIPANT_COLORS[hash % PARTICIPANT_COLORS.len()].to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn participant(client_id: &str, user: u128) -> Participant {
        Participant {
            client_id: client_id.to_owned(),
            user_id: UserId::new(Uuid::from_u128(user)),
            name: client_id.to_owned(),
            color: "#2563eb".to_owned(),
            cursor: None,
            can_write: true,
        }
    }

    #[test]
    fn hub_tracks_join_presence_and_leave() {
        let hub = CollabHub::new();
        let artifact = Uuid::from_u128(0x99);
        let (_room, mut rx) = hub.join(artifact, participant("a", 1));
        hub.join(artifact, participant("b", 2));
        assert_eq!(hub.participants(artifact).len(), 2);

        let cursor = CursorPosition { line: 3, column: 7 };
        assert!(hub.set_cursor(artifact, "a", Some(cursor)));
        hub.broadcast(
            artifact,
            &json!({ "type": "presence", "client_id": "a", "cursor": cursor }),
        );
        let frame: Value = serde_json::from_str(&rx.try_recv().unwrap()).unwrap();
        assert_eq!(frame["type"], json!("presence"));
        assert_eq!(frame["cursor"]["line"], json!(3));

        assert_eq!(hub.set_name(artifact, "a", "Alice").unwrap().len(), 2);
        let remaining = hub.leave(artifact, "a");
        assert_eq!(remaining.len(), 1);
        assert_eq!(remaining[0].client_id, "b");
    }

    #[test]
    fn cursor_is_clamped_and_null_clears() {
        let cursor = parse_cursor(Some(&json!({"line": 5, "column": 9}))).unwrap();
        assert_eq!(cursor, CursorPosition { line: 5, column: 9 });
        assert_eq!(parse_cursor(Some(&Value::Null)), None);
        assert_eq!(parse_cursor(Some(&json!({"line": "x"}))), None);
        let clamped = parse_cursor(Some(&json!({"line": u64::MAX, "column": u64::MAX}))).unwrap();
        assert_eq!(clamped.line, MAX_CURSOR_LINE);
    }

    #[test]
    fn colors_and_names_are_stable_and_bounded() {
        let user = UserId::new(Uuid::from_u128(0xabc));
        assert_eq!(participant_color(user), participant_color(user));
        assert!(PARTICIPANT_COLORS.contains(&participant_color(user).as_str()));
        assert!(default_name(user).starts_with("成员 "));
    }

    #[test]
    fn content_limit_constant_is_shared_with_routes() {
        assert_eq!(crate::routes::MAX_ARTIFACT_CONTENT_CHARS, 500_000);
    }
}
