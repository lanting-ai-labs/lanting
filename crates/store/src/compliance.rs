//! Workspace-wide compliance search and export repositories.

use std::collections::HashMap;

use chrono::{DateTime, Utc};
use lanting_types::{SessionId, SpaceId, UserId};

use crate::error::Result;
use crate::models::{MessageRow, SessionRow};
use crate::tx::TenantTx;
use crate::{messages, users};

/// Filters accepted by the compliance conversation search.
#[derive(Clone, Debug, Default)]
pub struct ComplianceFilter {
    /// Optional keyword matched against titles and message content.
    pub query: Option<String>,
    /// Inclusive lower bound on session update time.
    pub from: Option<DateTime<Utc>>,
    /// Exclusive upper bound on session update time.
    pub to: Option<DateTime<Utc>>,
    /// Matches the conversation creator or any message author.
    pub user_id: Option<UserId>,
    /// Restricts the search to one conversation.
    pub session_id: Option<SessionId>,
    /// Maximum conversations to return.
    pub limit: i64,
}

/// One conversation and its messages with author identity metadata.
#[derive(Clone, Debug)]
pub struct ComplianceConversation {
    /// Stored session row.
    pub session: SessionRow,
    /// Creator email, when the account still exists.
    pub created_by_email: Option<String>,
    /// Creator display name, when the account still exists.
    pub created_by_display_name: Option<String>,
    /// Full chronological transcript with author metadata.
    pub messages: Vec<ComplianceMessage>,
}

/// One compliance message with author identity metadata.
#[derive(Clone, Debug)]
pub struct ComplianceMessage {
    /// Stored message row.
    pub message: MessageRow,
    /// Author email, when the account still exists.
    pub created_by_email: Option<String>,
    /// Author display name, when the account still exists.
    pub created_by_display_name: Option<String>,
}

/// Searches all retained conversations in one space, including temporary
/// chats and hidden branches.
pub async fn search(
    tx: &mut TenantTx<'_>,
    space_id: SpaceId,
    filter: &ComplianceFilter,
) -> Result<Vec<ComplianceConversation>> {
    let tenant_id = tx.tenant_id();
    let pattern = filter.query.as_deref().map(like_pattern);
    let sessions = sqlx::query_as::<_, SessionRow>(
        "SELECT s.*
           FROM sessions AS s
          WHERE s.tenant_id = $1
            AND s.space_id = $2
            AND ($3::uuid IS NULL OR s.id = $3)
            AND ($4::timestamptz IS NULL OR s.updated_at >= $4)
            AND ($5::timestamptz IS NULL OR s.updated_at < $5)
            AND (
                $6::uuid IS NULL
                OR s.created_by_user_id = $6
                OR EXISTS (
                    SELECT 1
                      FROM messages AS authored
                     WHERE authored.tenant_id = s.tenant_id
                       AND authored.session_id = s.id
                       AND authored.created_by_user_id = $6
                )
            )
            AND (
                $7::text IS NULL
                OR s.title ILIKE $7 ESCAPE '\\'
                OR EXISTS (
                    SELECT 1
                      FROM messages AS searched,
                           LATERAL jsonb_array_elements(searched.parts) AS part
                     WHERE searched.tenant_id = s.tenant_id
                       AND searched.session_id = s.id
                       AND (
                           part->>'text' ILIKE $7 ESCAPE '\\'
                           OR part->>'content' ILIKE $7 ESCAPE '\\'
                           OR part->>'name' ILIKE $7 ESCAPE '\\'
                       )
                )
            )
          ORDER BY s.updated_at DESC, s.id
          LIMIT $8",
    )
    .bind(tenant_id.into_inner())
    .bind(space_id.into_inner())
    .bind(filter.session_id.map(SessionId::into_inner))
    .bind(filter.from)
    .bind(filter.to)
    .bind(filter.user_id.map(UserId::into_inner))
    .bind(pattern.as_deref())
    .bind(filter.limit.clamp(1, 200))
    .fetch_all(tx.conn())
    .await?;

    let mut identities: HashMap<UserId, (String, String)> = HashMap::new();
    let mut conversations = Vec::with_capacity(sessions.len());
    for session in sessions {
        let creator = identity(tx, session.created_by_user_id, &mut identities).await?;
        let rows = messages::list_all_by_session(tx, session.id).await?;
        let mut output = Vec::with_capacity(rows.len());
        for message in rows {
            let author = identity(tx, message.created_by_user_id, &mut identities).await?;
            output.push(ComplianceMessage {
                message,
                created_by_email: author.as_ref().map(|(email, _)| email.clone()),
                created_by_display_name: author.as_ref().map(|(_, name)| name.clone()),
            });
        }
        conversations.push(ComplianceConversation {
            session,
            created_by_email: creator.as_ref().map(|(email, _)| email.clone()),
            created_by_display_name: creator.as_ref().map(|(_, name)| name.clone()),
            messages: output,
        });
    }
    Ok(conversations)
}

async fn identity(
    tx: &mut TenantTx<'_>,
    user_id: Option<UserId>,
    cache: &mut HashMap<UserId, (String, String)>,
) -> Result<Option<(String, String)>> {
    let Some(user_id) = user_id else {
        return Ok(None);
    };
    if let Some(identity) = cache.get(&user_id) {
        return Ok(Some(identity.clone()));
    }
    let user = users::get(tx, user_id).await?;
    let identity = (user.email, user.display_name);
    cache.insert(user_id, identity.clone());
    Ok(Some(identity))
}

fn like_pattern(query: &str) -> String {
    let mut pattern = String::with_capacity(query.len() + 2);
    pattern.push('%');
    for ch in query.chars() {
        if matches!(ch, '%' | '_' | '\\') {
            pattern.push('\\');
        }
        pattern.push(ch);
    }
    pattern.push('%');
    pattern
}
