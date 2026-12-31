//! Repository for `messages`.

use chrono::{DateTime, Utc};
use lanting_types::{MessageId, Part, Role, RunId, SessionId, UserId};
use sqlx::types::Json;
use uuid::Uuid;

use crate::error::{Result, StoreError};
use crate::models::{MessageRow, role_to_db};
use crate::tx::TenantTx;

/// The maximum number of messages a single [`list_by_session`] call returns.
pub const MAX_LIST_LIMIT: i64 = 500;

/// One matching text message from another conversation, used for chat-history
/// reference during prompt assembly.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HistoryMessage {
    /// Conversation the message belongs to.
    pub session_id: SessionId,
    /// Title of that conversation.
    pub session_title: String,
    /// Author role (`user` or `assistant`).
    pub role: String,
    /// Plain text extracted from the message parts.
    pub text: String,
}

/// Fields required to append a message to a session.
#[derive(Clone, Debug)]
pub struct NewMessage<'a> {
    /// Session the message belongs to.
    pub session_id: SessionId,
    /// Author role.
    pub role: Role,
    /// Ordered content parts.
    pub parts: &'a [Part],
    /// Run that produced the message, when applicable.
    pub run_id: Option<RunId>,
}

/// One user-authored turn in a session, with its session-wide ordinal.
#[derive(Clone, Debug, PartialEq)]
pub struct TurnRow {
    /// One-based position among the session's user messages.
    pub number: i64,
    /// User message that starts the turn.
    pub message_id: MessageId,
    /// Content of the user message.
    pub parts: Vec<Part>,
    /// Creation timestamp (UTC).
    pub created_at: DateTime<Utc>,
}

/// Appends a message to a session and returns the stored row.
///
/// `space_id` is copied from the session inside the statement, so the caller
/// cannot attach a message to a space it does not belong to. A session that
/// does not exist in this tenant yields [`StoreError::NotFound`].
pub async fn insert(tx: &mut TenantTx<'_>, new: NewMessage<'_>) -> Result<MessageRow> {
    insert_with_author(tx, new, None).await
}

/// Appends a message while recording the user who authored it.
pub async fn insert_with_author(
    tx: &mut TenantTx<'_>,
    new: NewMessage<'_>,
    created_by_user_id: Option<UserId>,
) -> Result<MessageRow> {
    let id = MessageId::new(Uuid::new_v4());
    let tenant_id = tx.tenant_id();

    let row = sqlx::query_as::<_, MessageRow>(
        "INSERT INTO messages
             (id, tenant_id, space_id, session_id, role, parts, run_id, created_by_user_id)
         SELECT $1, $2, s.space_id, s.id, $3, $4, $5, $7
           FROM sessions AS s
          WHERE s.tenant_id = $2 AND s.id = $6
         RETURNING *",
    )
    .bind(id.into_inner())
    .bind(tenant_id.into_inner())
    .bind(role_to_db(new.role))
    .bind(Json(new.parts))
    .bind(new.run_id.map(RunId::into_inner))
    .bind(new.session_id.into_inner())
    .bind(created_by_user_id.map(UserId::into_inner))
    .fetch_optional(tx.conn())
    .await?;

    row.ok_or_else(|| StoreError::not_found("session", new.session_id))
}

/// Lists `(message_id, author_user_id)` pairs for one session.
pub async fn authors_for_session(
    tx: &mut TenantTx<'_>,
    session_id: SessionId,
) -> Result<Vec<(MessageId, UserId)>> {
    let tenant_id = tx.tenant_id();
    let rows: Vec<(Uuid, Uuid)> = sqlx::query_as(
        "SELECT id, created_by_user_id
           FROM messages
          WHERE tenant_id = $1
            AND session_id = $2
            AND created_by_user_id IS NOT NULL
          ORDER BY created_at, id",
    )
    .bind(tenant_id.into_inner())
    .bind(session_id.into_inner())
    .fetch_all(tx.conn())
    .await?;
    Ok(rows
        .into_iter()
        .map(|(message_id, user_id)| (MessageId::new(message_id), UserId::new(user_id)))
        .collect())
}

/// Lists the messages of a session in chronological order.
pub async fn list_by_session(
    tx: &mut TenantTx<'_>,
    session_id: SessionId,
    limit: i64,
) -> Result<Vec<MessageRow>> {
    let tenant_id = tx.tenant_id();
    let limit = limit.clamp(1, MAX_LIST_LIMIT);

    let rows = sqlx::query_as::<_, MessageRow>(
        "SELECT * FROM messages
          WHERE tenant_id = $1 AND session_id = $2
          ORDER BY created_at, id
          LIMIT $3",
    )
    .bind(tenant_id.into_inner())
    .bind(session_id.into_inner())
    .bind(limit)
    .fetch_all(tx.conn())
    .await?;

    Ok(rows)
}

const COUNT_BY_SESSION_SQL: &str = "SELECT COUNT(*)
       FROM messages
      WHERE tenant_id = $1
        AND session_id = $2";

const LIST_AFTER_COUNT_BY_SESSION_SQL: &str = "SELECT *
       FROM messages
      WHERE tenant_id = $1
        AND session_id = $2
      ORDER BY created_at, id
      LIMIT $3
     OFFSET $4";

/// Counts the messages of a session in the current tenant.
pub async fn count_by_session(tx: &mut TenantTx<'_>, session_id: SessionId) -> Result<i64> {
    let tenant_id = tx.tenant_id();

    let count = sqlx::query_scalar::<_, i64>(COUNT_BY_SESSION_SQL)
        .bind(tenant_id.into_inner())
        .bind(session_id.into_inner())
        .fetch_one(tx.conn())
        .await?;

    Ok(count)
}

/// Lists a page of messages from a session in chronological order.
///
/// `offset` is clamped to non-negative values and `limit` is clamped to
/// `1..=MAX_LIST_LIMIT`.
pub async fn list_after_count_by_session(
    tx: &mut TenantTx<'_>,
    session_id: SessionId,
    offset: i64,
    limit: i64,
) -> Result<Vec<MessageRow>> {
    let tenant_id = tx.tenant_id();
    let (offset, limit) = clamp_page_bounds(offset, limit);

    let rows = sqlx::query_as::<_, MessageRow>(LIST_AFTER_COUNT_BY_SESSION_SQL)
        .bind(tenant_id.into_inner())
        .bind(session_id.into_inner())
        .bind(limit)
        .bind(offset)
        .fetch_all(tx.conn())
        .await?;

    Ok(rows)
}

fn clamp_page_bounds(offset: i64, limit: i64) -> (i64, i64) {
    (offset.max(0), limit.clamp(1, MAX_LIST_LIMIT))
}

/// Lists the most recent messages of a session in chronological order.
///
/// The newest `limit` rows are selected, then sorted oldest-first so callers
/// can render or replay them directly while long sessions stay bounded.
pub async fn list_recent_by_session(
    tx: &mut TenantTx<'_>,
    session_id: SessionId,
    limit: i64,
) -> Result<Vec<MessageRow>> {
    let tenant_id = tx.tenant_id();
    let limit = limit.clamp(1, MAX_LIST_LIMIT);

    let rows = sqlx::query_as::<_, MessageRow>(
        "SELECT * FROM (
             SELECT * FROM messages
              WHERE tenant_id = $1 AND session_id = $2
              ORDER BY created_at DESC, id DESC
              LIMIT $3
         ) recent
         ORDER BY created_at, id",
    )
    .bind(tenant_id.into_inner())
    .bind(session_id.into_inner())
    .bind(limit)
    .fetch_all(tx.conn())
    .await?;

    Ok(rows)
}

/// Lists the newest messages strictly before `before_message_id`, returning
/// the selected page in chronological order.
pub async fn list_recent_before_message(
    tx: &mut TenantTx<'_>,
    session_id: SessionId,
    before_message_id: MessageId,
    limit: i64,
) -> Result<Vec<MessageRow>> {
    let tenant_id = tx.tenant_id();
    let anchor = sqlx::query_as::<_, MessageRow>(
        "SELECT * FROM messages
          WHERE tenant_id = $1 AND session_id = $2 AND id = $3",
    )
    .bind(tenant_id.into_inner())
    .bind(session_id.into_inner())
    .bind(before_message_id.into_inner())
    .fetch_optional(tx.conn())
    .await?
    .ok_or_else(|| StoreError::not_found("message", before_message_id))?;
    let limit = limit.clamp(1, MAX_LIST_LIMIT);
    let rows = sqlx::query_as::<_, MessageRow>(
        "SELECT * FROM (
             SELECT * FROM messages
              WHERE tenant_id = $1
                AND session_id = $2
                AND (created_at, id) < ($3, $4)
              ORDER BY created_at DESC, id DESC
              LIMIT $5
         ) older
         ORDER BY created_at, id",
    )
    .bind(tenant_id.into_inner())
    .bind(session_id.into_inner())
    .bind(anchor.created_at)
    .bind(anchor.id.into_inner())
    .bind(limit)
    .fetch_all(tx.conn())
    .await?;
    Ok(rows)
}

/// Counts the user-authored turns in a session.
pub async fn count_turns_by_session(tx: &mut TenantTx<'_>, session_id: SessionId) -> Result<i64> {
    let tenant_id = tx.tenant_id();
    let count = sqlx::query_scalar::<_, i64>(
        "SELECT COUNT(*)
           FROM messages
          WHERE tenant_id = $1
            AND session_id = $2
            AND role = 'user'",
    )
    .bind(tenant_id.into_inner())
    .bind(session_id.into_inner())
    .fetch_one(tx.conn())
    .await?;
    Ok(count)
}

/// Lists the newest user-authored turns, oldest-first within the returned page.
///
/// Turn numbers are session-wide, so they remain stable when older pages are
/// loaded. `before_message_id` must identify a user message in the session.
pub async fn list_recent_turns_before(
    tx: &mut TenantTx<'_>,
    session_id: SessionId,
    before_message_id: Option<MessageId>,
    limit: i64,
) -> Result<Vec<TurnRow>> {
    let tenant_id = tx.tenant_id();
    let anchor = match before_message_id {
        Some(message_id) => Some(
            sqlx::query_as::<_, (DateTime<Utc>, Uuid)>(
                "SELECT created_at, id
                   FROM messages
                  WHERE tenant_id = $1
                    AND session_id = $2
                    AND id = $3
                    AND role = 'user'",
            )
            .bind(tenant_id.into_inner())
            .bind(session_id.into_inner())
            .bind(message_id.into_inner())
            .fetch_optional(tx.conn())
            .await?
            .ok_or_else(|| StoreError::not_found("turn", message_id))?,
        ),
        None => None,
    };
    let limit = limit.clamp(1, MAX_LIST_LIMIT);
    let rows = match anchor {
        Some((created_at, id)) => {
            sqlx::query_as::<_, (i64, Uuid, Json<Vec<Part>>, DateTime<Utc>)>(
                "SELECT number, id, parts, created_at
                   FROM (
                     SELECT id,
                            parts,
                            created_at,
                            ROW_NUMBER() OVER (ORDER BY created_at, id) AS number
                       FROM messages
                      WHERE tenant_id = $1
                        AND session_id = $2
                        AND role = 'user'
                   ) numbered
                  WHERE (created_at, id) < ($3, $4)
                  ORDER BY created_at DESC, id DESC
                  LIMIT $5",
            )
            .bind(tenant_id.into_inner())
            .bind(session_id.into_inner())
            .bind(created_at)
            .bind(id)
            .bind(limit)
            .fetch_all(tx.conn())
            .await?
        }
        None => {
            sqlx::query_as::<_, (i64, Uuid, Json<Vec<Part>>, DateTime<Utc>)>(
                "SELECT number, id, parts, created_at
                   FROM (
                     SELECT id,
                            parts,
                            created_at,
                            ROW_NUMBER() OVER (ORDER BY created_at, id) AS number
                       FROM messages
                      WHERE tenant_id = $1
                        AND session_id = $2
                        AND role = 'user'
                   ) numbered
                  ORDER BY created_at DESC, id DESC
                  LIMIT $3",
            )
            .bind(tenant_id.into_inner())
            .bind(session_id.into_inner())
            .bind(limit)
            .fetch_all(tx.conn())
            .await?
        }
    };
    Ok(rows
        .into_iter()
        .rev()
        .map(|(number, message_id, parts, created_at)| TurnRow {
            number,
            message_id: MessageId::new(message_id),
            parts: parts.0,
            created_at,
        })
        .collect())
}

/// Lists every message of a session in chronological order, for exports.
pub async fn list_all_by_session(
    tx: &mut TenantTx<'_>,
    session_id: SessionId,
) -> Result<Vec<MessageRow>> {
    let tenant_id = tx.tenant_id();
    let rows = sqlx::query_as::<_, MessageRow>(
        "SELECT * FROM messages
          WHERE tenant_id = $1 AND session_id = $2
          ORDER BY created_at, id",
    )
    .bind(tenant_id.into_inner())
    .bind(session_id.into_inner())
    .fetch_all(tx.conn())
    .await?;
    Ok(rows)
}

/// Lists messages strictly before `before_message_id`, or the whole transcript
/// when no anchor is given. The anchor must belong to `session_id`.
pub async fn list_before_message(
    tx: &mut TenantTx<'_>,
    session_id: SessionId,
    before_message_id: Option<MessageId>,
) -> Result<Vec<MessageRow>> {
    let Some(before_message_id) = before_message_id else {
        return list_all_by_session(tx, session_id).await;
    };
    let tenant_id = tx.tenant_id();
    let anchor = sqlx::query_as::<_, MessageRow>(
        "SELECT * FROM messages
          WHERE tenant_id = $1 AND session_id = $2 AND id = $3",
    )
    .bind(tenant_id.into_inner())
    .bind(session_id.into_inner())
    .bind(before_message_id.into_inner())
    .fetch_optional(tx.conn())
    .await?
    .ok_or_else(|| StoreError::not_found("message", before_message_id))?;

    let rows = sqlx::query_as::<_, MessageRow>(
        "SELECT * FROM messages
          WHERE tenant_id = $1
            AND session_id = $2
            AND (created_at, id) < ($3, $4)
          ORDER BY created_at, id",
    )
    .bind(tenant_id.into_inner())
    .bind(session_id.into_inner())
    .bind(anchor.created_at)
    .bind(anchor.id.into_inner())
    .fetch_all(tx.conn())
    .await?;
    Ok(rows)
}

const HISTORY_SEARCH_SQL: &str = "SELECT s.id, s.title, m.role,
            string_agg(part->>'text', E'\\n' ORDER BY part_ord)
       FROM messages AS m
       JOIN sessions AS s
         ON s.tenant_id = m.tenant_id AND s.id = m.session_id
       CROSS JOIN LATERAL jsonb_array_elements(m.parts)
         WITH ORDINALITY AS p(part, part_ord)
      WHERE m.tenant_id = $1
        AND m.space_id = $2
        AND m.session_id <> $3
        AND m.role IN ('user', 'assistant')
        AND NOT s.temporary
        AND NOT s.locked
        AND p.part->>'type' = 'text'
        AND p.part->>'text' ILIKE ANY($4::text[])
      GROUP BY s.id, s.title, m.id, m.role, m.created_at
      ORDER BY m.created_at DESC, m.id DESC
      LIMIT $5";

/// Searches recent user/assistant messages in other conversations of a space.
///
/// Temporary chats and the current conversation are excluded. Matching is
/// case-insensitive and literal per keyword; results are newest first.
pub async fn search_history(
    tx: &mut TenantTx<'_>,
    space_id: lanting_types::SpaceId,
    exclude_session_id: SessionId,
    query: &str,
    limit: i64,
) -> Result<Vec<HistoryMessage>> {
    let patterns = history_patterns(query);
    if patterns.is_empty() {
        return Ok(Vec::new());
    }
    let tenant_id = tx.tenant_id();
    let rows: Vec<(Uuid, String, String, String)> = sqlx::query_as(HISTORY_SEARCH_SQL)
        .bind(tenant_id.into_inner())
        .bind(space_id.into_inner())
        .bind(exclude_session_id.into_inner())
        .bind(&patterns)
        .bind(limit.clamp(1, 20))
        .fetch_all(tx.conn())
        .await?;
    Ok(rows
        .into_iter()
        .map(|(session_id, session_title, role, text)| HistoryMessage {
            session_id: SessionId::new(session_id),
            session_title,
            role,
            text,
        })
        .collect())
}

/// Extracts literal `ILIKE` patterns from the user's query.
///
/// Words are split on punctuation and whitespace, short tokens are ignored and
/// wildcard characters are escaped so user text cannot widen the match.
pub fn history_patterns(query: &str) -> Vec<String> {
    let mut patterns = Vec::new();
    let mut current = String::new();
    let flush = |token: &mut String, patterns: &mut Vec<String>| {
        let trimmed = token.trim();
        if trimmed.chars().count() >= 2 && patterns.len() < 8 {
            let mut pattern = String::with_capacity(trimmed.len() + 2);
            pattern.push('%');
            for ch in trimmed.chars() {
                if matches!(ch, '%' | '_' | '\\') {
                    pattern.push('\\');
                }
                pattern.push(ch);
            }
            pattern.push('%');
            if !patterns.contains(&pattern) {
                patterns.push(pattern);
            }
        }
        token.clear();
    };
    for ch in query.chars() {
        if ch.is_alphanumeric() {
            current.push(ch);
        } else {
            flush(&mut current, &mut patterns);
        }
    }
    flush(&mut current, &mut patterns);
    patterns
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn history_patterns_split_words_and_ignore_short_tokens() {
        assert_eq!(
            history_patterns("coffee, 拿铁 and 100%_done"),
            vec!["%coffee%", "%拿铁%", "%and%", "%100%", "%done%"]
        );
        assert!(history_patterns("a  !").is_empty());
        assert_eq!(history_patterns("coffee coffee").len(), 1);
        assert!(history_patterns(&"word ".repeat(20)).len() <= 8);
    }

    #[test]
    fn history_search_sql_scopes_to_space_and_excludes_current_and_temporary() {
        assert!(HISTORY_SEARCH_SQL.contains("m.space_id = $2"));
        assert!(HISTORY_SEARCH_SQL.contains("m.session_id <> $3"));
        assert!(HISTORY_SEARCH_SQL.contains("AND NOT s.temporary"));
        assert!(HISTORY_SEARCH_SQL.contains("AND NOT s.locked"));
        assert!(HISTORY_SEARCH_SQL.contains("ILIKE ANY($4::text[])"));
        assert!(HISTORY_SEARCH_SQL.contains("m.role IN ('user', 'assistant')"));
    }

    #[test]
    fn pagination_queries_scope_to_tenant_and_session() {
        let count_sql = COUNT_BY_SESSION_SQL
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        let list_sql = LIST_AFTER_COUNT_BY_SESSION_SQL
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");

        assert_eq!(
            count_sql,
            "SELECT COUNT(*) FROM messages WHERE tenant_id = $1 AND session_id = $2"
        );
        assert_eq!(
            list_sql,
            "SELECT * FROM messages WHERE tenant_id = $1 AND session_id = $2 ORDER BY created_at, id LIMIT $3 OFFSET $4"
        );
    }

    #[test]
    fn page_bounds_are_clamped() {
        assert_eq!(clamp_page_bounds(-10, 0), (0, 1));
        assert_eq!(
            clamp_page_bounds(25, MAX_LIST_LIMIT + 1),
            (25, MAX_LIST_LIMIT)
        );
        assert_eq!(clamp_page_bounds(i64::MIN, i64::MIN), (0, 1));
        assert_eq!(clamp_page_bounds(i64::MAX, 42), (i64::MAX, 42));
    }
}
