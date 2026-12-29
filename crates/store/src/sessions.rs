//! Repository for `sessions`.
//!
//! Every statement filters on `tenant_id` as well as relying on row level
//! security, so a missing tenant context can never widen the result set.

use std::collections::HashSet;

use chrono::Utc;
use lanting_types::{MessageId, ProjectId, SessionId, SpaceId, UserId};
use uuid::Uuid;

use crate::error::{Result, StoreError};
use crate::locked_chat;
use crate::models::SessionRow;
use crate::tx::TenantTx;

/// The maximum number of sessions a single [`list`] or [`search`] call
/// returns.
pub const MAX_LIST_LIMIT: i64 = 200;

/// Fields required to create a session.
#[derive(Clone, Debug)]
pub struct NewSession<'a> {
    /// Space the session lives in.
    pub space_id: SpaceId,
    /// Optional project the session belongs to.
    pub project_id: Option<ProjectId>,
    /// Title shown in the sidebar.
    pub title: &'a str,
    /// Temporary sessions are hidden from history and excluded from memory.
    pub temporary: bool,
    /// Whether this is a shared group conversation.
    pub group_chat: bool,
    /// User who created the session.
    pub created_by_user_id: Option<UserId>,
}

/// Filters of a session list query.
#[derive(Clone, Copy, Debug)]
pub struct SessionFilter {
    /// Narrows the list to one space.
    pub space_id: Option<SpaceId>,
    /// Narrows the list to the sessions of one project.
    pub project_id: Option<ProjectId>,
    /// `None` keeps the M0 behaviour and hides archived sessions;
    /// `Some(false)` hides them explicitly, `Some(true)` returns only the
    /// archived ones.
    pub archived: Option<bool>,
    /// Upper bound on the number of rows, clamped to `1..=MAX_LIST_LIMIT`.
    pub limit: i64,
    /// Number of rows to skip, clamped to non-negative.
    pub offset: i64,
}

/// Fields required to create a hidden branch session of a root conversation.
#[derive(Clone, Debug)]
pub struct NewBranchSession<'a> {
    /// Space the session lives in.
    pub space_id: SpaceId,
    /// Optional project the session belongs to.
    pub project_id: Option<ProjectId>,
    /// Title shown in the sidebar (inherited from the root).
    pub title: &'a str,
    /// Temporary sessions are hidden from history and excluded from memory.
    pub temporary: bool,
    /// Whether this is a shared group conversation.
    pub group_chat: bool,
    /// User who created the session.
    pub created_by_user_id: Option<UserId>,
    /// Root conversation this branch belongs to.
    pub parent_session_id: SessionId,
    /// Message that was replaced at the branch point.
    pub branch_point_message_id: Option<MessageId>,
    /// Number of copied messages before the replacement.
    pub branch_point_index: Option<i32>,
}

/// A partial update of a session.
///
/// `None` leaves a field untouched. `project_id` is doubly optional so the
/// caller can tell "leave the project alone" (`None`) from "detach the session
/// from its project" (`Some(None)`).
#[derive(Clone, Debug, Default)]
pub struct SessionUpdate<'a> {
    /// New title.
    pub title: Option<&'a str>,
    /// New pinned flag.
    pub pinned: Option<bool>,
    /// New archived flag.
    pub archived: Option<bool>,
    /// New project; `Some(None)` clears it.
    pub project_id: Option<Option<ProjectId>>,
}

/// Creates a session in the tenant of `tx` and returns the stored row.
///
/// A `project_id` has to name a project of the same space, otherwise the call
/// fails with [`StoreError::NotFound`].
pub async fn create(tx: &mut TenantTx<'_>, new: NewSession<'_>) -> Result<SessionRow> {
    let id = SessionId::new(Uuid::new_v4());
    let tenant_id = tx.tenant_id();

    if let Some(project_id) = new.project_id {
        ensure_project_in_space(tx, project_id, new.space_id).await?;
    }

    let row = sqlx::query_as::<_, SessionRow>(
        "INSERT INTO sessions
             (id, tenant_id, space_id, project_id, title, temporary, group_chat, created_by_user_id)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8)
         RETURNING *",
    )
    .bind(id.into_inner())
    .bind(tenant_id.into_inner())
    .bind(new.space_id.into_inner())
    .bind(new.project_id.map(ProjectId::into_inner))
    .bind(new.title)
    .bind(new.temporary)
    .bind(new.group_chat)
    .bind(new.created_by_user_id.map(UserId::into_inner))
    .fetch_one(tx.conn())
    .await?;

    Ok(row)
}

/// Creates a hidden branch session of a root conversation.
pub async fn create_branch(tx: &mut TenantTx<'_>, new: NewBranchSession<'_>) -> Result<SessionRow> {
    let id = SessionId::new(Uuid::new_v4());
    let tenant_id = tx.tenant_id();
    if let Some(project_id) = new.project_id {
        ensure_project_in_space(tx, project_id, new.space_id).await?;
    }
    let row = sqlx::query_as::<_, SessionRow>(
        "INSERT INTO sessions
             (id, tenant_id, space_id, project_id, title, temporary, group_chat, created_by_user_id,
              parent_session_id, branch_point_message_id, branch_point_index)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11)
         RETURNING *",
    )
    .bind(id.into_inner())
    .bind(tenant_id.into_inner())
    .bind(new.space_id.into_inner())
    .bind(new.project_id.map(ProjectId::into_inner))
    .bind(new.title)
    .bind(new.temporary)
    .bind(new.group_chat)
    .bind(new.created_by_user_id.map(UserId::into_inner))
    .bind(new.parent_session_id.into_inner())
    .bind(new.branch_point_message_id.map(MessageId::into_inner))
    .bind(new.branch_point_index)
    .fetch_one(tx.conn())
    .await?;
    Ok(row)
}

/// Returns the root conversation and every branch of `session_id`, root first.
pub async fn family(tx: &mut TenantTx<'_>, session_id: SessionId) -> Result<Vec<SessionRow>> {
    let tenant_id = tx.tenant_id();
    let session = get(tx, session_id).await?;
    let root_id = session.parent_session_id.unwrap_or(session.id);
    let rows = sqlx::query_as::<_, SessionRow>(
        "SELECT * FROM sessions
          WHERE tenant_id = $1
            AND (id = $2 OR parent_session_id = $2)
          ORDER BY (id = $2) DESC, created_at ASC, id ASC",
    )
    .bind(tenant_id.into_inner())
    .bind(root_id.into_inner())
    .fetch_all(tx.conn())
    .await?;
    Ok(rows)
}

/// Loads a session by id, or [`StoreError::NotFound`] when it does not exist
/// in this tenant.
pub async fn get(tx: &mut TenantTx<'_>, id: SessionId) -> Result<SessionRow> {
    let tenant_id = tx.tenant_id();

    let row =
        sqlx::query_as::<_, SessionRow>("SELECT * FROM sessions WHERE tenant_id = $1 AND id = $2")
            .bind(tenant_id.into_inner())
            .bind(id.into_inner())
            .fetch_optional(tx.conn())
            .await?;

    row.ok_or_else(|| StoreError::not_found("session", id))
}

/// Lists sessions of the tenant, most recently updated first.
///
/// `filter.archived` selects the archived state: `None` (the M0 default) hides
/// archived sessions, `Some(false)` hides them explicitly and `Some(true)`
/// returns only archived ones.
pub async fn list(tx: &mut TenantTx<'_>, filter: SessionFilter) -> Result<Vec<SessionRow>> {
    let tenant_id = tx.tenant_id();
    let limit = filter.limit.clamp(1, MAX_LIST_LIMIT);
    let offset = filter.offset.max(0);
    let archived = filter.archived.unwrap_or(false);

    let rows = sqlx::query_as::<_, SessionRow>(
        "SELECT * FROM sessions
          WHERE tenant_id = $1
            AND ($2::uuid IS NULL OR space_id = $2)
            AND ($3::uuid IS NULL OR project_id = $3)
            AND archived = $4
            AND NOT temporary
            AND NOT locked
            AND parent_session_id IS NULL
          ORDER BY updated_at DESC, id
          LIMIT $5 OFFSET $6",
    )
    .bind(tenant_id.into_inner())
    .bind(filter.space_id.map(SpaceId::into_inner))
    .bind(filter.project_id.map(ProjectId::into_inner))
    .bind(archived)
    .bind(limit)
    .bind(offset)
    .fetch_all(tx.conn())
    .await?;

    Ok(rows)
}

/// Lists every non-temporary session of one space for account export.
pub async fn list_for_export(tx: &mut TenantTx<'_>, space_id: SpaceId) -> Result<Vec<SessionRow>> {
    let tenant_id = tx.tenant_id();
    let rows = sqlx::query_as::<_, SessionRow>(
        "SELECT * FROM sessions
          WHERE tenant_id = $1 AND space_id = $2 AND NOT temporary
          ORDER BY created_at, id",
    )
    .bind(tenant_id.into_inner())
    .bind(space_id.into_inner())
    .fetch_all(tx.conn())
    .await?;
    Ok(rows)
}

/// The statement behind [`search`].
///
/// The `project_id` and `archived` predicates mirror [`list`], so a search can
/// never surface an archived session or one of another project when the caller
/// filtered them out.
const SEARCH_SQL: &str = r"SELECT * FROM sessions
           WHERE tenant_id = $1
             AND ($2::uuid IS NULL OR space_id = $2)
             AND ($3::uuid IS NULL OR project_id = $3)
             AND archived = $4
             AND NOT temporary
             AND NOT locked
             AND parent_session_id IS NULL
             AND (
                 title ILIKE $5 ESCAPE '\'
                 OR EXISTS (
                     SELECT 1
                       FROM messages AS m,
                            LATERAL jsonb_array_elements(m.parts) AS part
                      WHERE m.tenant_id = sessions.tenant_id
                        AND m.session_id = sessions.id
                        AND part->>'type' = 'text'
                        AND part->>'text' ILIKE $5 ESCAPE '\'
                 )
             )
           ORDER BY updated_at DESC, id
           LIMIT $6 OFFSET $7";

/// Searches the sessions of the tenant by title or message text, case
/// insensitive.
///
/// `query` is matched with `ILIKE '%query%'`; `%`, `_` and `\` are escaped so
/// the caller's text is matched literally. An empty query matches nothing.
/// `project_id` narrows the result to one project; `archived` has the same
/// meaning as in [`list`]: `None` (the M0 default) hides archived sessions,
/// `Some(false)` hides them explicitly and `Some(true)` returns only the
/// archived ones. Results are ordered most recently updated first and capped
/// at `limit`.
pub async fn search(
    tx: &mut TenantTx<'_>,
    space_id: Option<SpaceId>,
    project_id: Option<ProjectId>,
    archived: Option<bool>,
    query: &str,
    limit: i64,
    offset: i64,
) -> Result<Vec<SessionRow>> {
    if query.trim().is_empty() {
        return Ok(Vec::new());
    }

    let tenant_id = tx.tenant_id();
    let limit = limit.clamp(1, MAX_LIST_LIMIT);
    let offset = offset.max(0);
    let archived = archived.unwrap_or(false);
    let pattern = like_pattern(query.trim());

    let rows = sqlx::query_as::<_, SessionRow>(SEARCH_SQL)
        .bind(tenant_id.into_inner())
        .bind(space_id.map(SpaceId::into_inner))
        .bind(project_id.map(ProjectId::into_inner))
        .bind(archived)
        .bind(pattern)
        .bind(limit)
        .bind(offset)
        .fetch_all(tx.conn())
        .await?;

    Ok(rows)
}

/// Applies `patch` to a session and bumps `updated_at`.
///
/// A session that does not exist in this tenant yields
/// [`StoreError::NotFound`]; a `project_id` that does not name a project of
/// the session's space does too.
pub async fn update(
    tx: &mut TenantTx<'_>,
    id: SessionId,
    patch: SessionUpdate<'_>,
) -> Result<SessionRow> {
    let tenant_id = tx.tenant_id();

    let session = get(tx, id).await?;
    if let Some(target_project_id) = patch.project_id {
        if let Some(project_id) = target_project_id {
            ensure_project_in_space(tx, project_id, session.space_id).await?;
        }
        let root_id = session.parent_session_id.unwrap_or(session.id);
        let family = sqlx::query_as::<_, (i64, i64)>(
            "SELECT count(*)::bigint,
                    count(*) FILTER (WHERE app_session_write_access(id))::bigint
               FROM sessions
              WHERE tenant_id = $1
                AND space_id = $2
                AND (id = $3 OR parent_session_id = $3)",
        )
        .bind(tenant_id.into_inner())
        .bind(session.space_id.into_inner())
        .bind(root_id.into_inner())
        .fetch_one(tx.conn())
        .await?;
        if family.0 == 0 || family.0 != family.1 {
            return Err(StoreError::not_found("session", id));
        }
        let moved = sqlx::query(
            "UPDATE sessions
                SET project_id = $4, updated_at = now()
              WHERE tenant_id = $1
                AND space_id = $2
                AND (id = $3 OR parent_session_id = $3)",
        )
        .bind(tenant_id.into_inner())
        .bind(session.space_id.into_inner())
        .bind(root_id.into_inner())
        .bind(target_project_id.map(ProjectId::into_inner))
        .execute(tx.conn())
        .await?
        .rows_affected();
        if moved < family.0 as u64 {
            return Err(StoreError::not_found("session", id));
        }
    }

    let row = sqlx::query_as::<_, SessionRow>(
        "UPDATE sessions
            SET title = COALESCE($3, title),
                pinned = COALESCE($4, pinned),
                archived = COALESCE($5, archived),
                updated_at = now()
          WHERE tenant_id = $1 AND id = $2
         RETURNING *",
    )
    .bind(tenant_id.into_inner())
    .bind(id.into_inner())
    .bind(patch.title)
    .bind(patch.pinned)
    .bind(patch.archived)
    .fetch_optional(tx.conn())
    .await?;

    row.ok_or_else(|| StoreError::not_found("session", id))
}

/// Deletes a session and, through the foreign keys, its messages, runs,
/// run events and usage records.
///
/// Returns [`StoreError::NotFound`] when the session does not exist in this
/// tenant.
pub async fn delete(tx: &mut TenantTx<'_>, id: SessionId) -> Result<()> {
    let tenant_id = tx.tenant_id();

    let deleted = sqlx::query("DELETE FROM sessions WHERE tenant_id = $1 AND id = $2")
        .bind(tenant_id.into_inner())
        .bind(id.into_inner())
        .execute(tx.conn())
        .await?
        .rows_affected();

    if deleted == 0 {
        return Err(StoreError::not_found("session", id));
    }

    Ok(())
}

/// Bulk operation applied to selected sessions or all caller-owned root chats.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BulkSessionAction {
    /// Archive matching sessions.
    Archive,
    /// Restore matching sessions from the archive.
    Unarchive,
    /// Pin matching sessions.
    Pin,
    /// Unpin matching sessions.
    Unpin,
    /// Permanently delete matching sessions and their dependent data.
    Delete,
    /// Move matching root sessions and their branch families to a project.
    Move,
}

/// Applies a bulk action atomically.
///
/// Explicit `session_ids` must all exist, be visible in the space and be
/// writable under project ACLs; otherwise the whole call fails and the
/// transaction rolls back. `None` scopes the action to caller-owned,
/// non-temporary, non-group root conversations in the space, optionally
/// filtered to one project. `target_project_id` is required for [`BulkSessionAction::Move`]
/// and forbidden for every other action; `Some(None)` detaches matching sessions
/// from their project.
pub async fn bulk_mutate(
    tx: &mut TenantTx<'_>,
    space_id: SpaceId,
    user_id: UserId,
    action: BulkSessionAction,
    session_ids: Option<&[SessionId]>,
    project_id: Option<ProjectId>,
    target_project_id: Option<Option<ProjectId>>,
) -> Result<u64> {
    let tenant_id = tx.tenant_id();
    let target_project_id = match (action, target_project_id) {
        (BulkSessionAction::Move, Some(target_project_id)) => {
            if let Some(project_id) = target_project_id {
                ensure_project_in_space(tx, project_id, space_id).await?;
            }
            Some(target_project_id)
        }
        (BulkSessionAction::Move, None) => {
            return Err(StoreError::Conflict(
                "target_project_id is required for move".to_owned(),
            ));
        }
        (_, Some(_)) => {
            return Err(StoreError::Conflict(
                "target_project_id is only valid for move".to_owned(),
            ));
        }
        (_, None) => None,
    };
    if let Some(session_ids) = session_ids {
        let ids: Vec<Uuid> = session_ids
            .iter()
            .map(|id| id.into_inner())
            .collect::<HashSet<_>>()
            .into_iter()
            .collect();
        if ids.is_empty() {
            return Ok(0);
        }
        ensure_sessions_writable(tx, space_id, &ids).await?;
        if action == BulkSessionAction::Move {
            let roots = sqlx::query_scalar::<_, Uuid>(
                "SELECT DISTINCT COALESCE(parent_session_id, id)
                   FROM sessions
                  WHERE tenant_id = $1
                    AND space_id = $2
                    AND id = ANY($3::uuid[])",
            )
            .bind(tenant_id.into_inner())
            .bind(space_id.into_inner())
            .bind(&ids)
            .fetch_all(tx.conn())
            .await?;
            move_session_families(
                tx,
                space_id,
                &roots,
                target_project_id.expect("move target validated above"),
            )
            .await?;
            return Ok(ids.len() as u64);
        }
        let sql = match action {
            BulkSessionAction::Archive => {
                "UPDATE sessions
                    SET archived = true, updated_at = now()
                  WHERE tenant_id = $1 AND space_id = $2 AND id = ANY($3::uuid[])"
            }
            BulkSessionAction::Unarchive => {
                "UPDATE sessions
                    SET archived = false, updated_at = now()
                  WHERE tenant_id = $1 AND space_id = $2 AND id = ANY($3::uuid[])"
            }
            BulkSessionAction::Pin => {
                "UPDATE sessions
                    SET pinned = true, updated_at = now()
                  WHERE tenant_id = $1 AND space_id = $2 AND id = ANY($3::uuid[])"
            }
            BulkSessionAction::Unpin => {
                "UPDATE sessions
                    SET pinned = false, updated_at = now()
                  WHERE tenant_id = $1 AND space_id = $2 AND id = ANY($3::uuid[])"
            }
            BulkSessionAction::Delete => {
                "DELETE FROM sessions
                  WHERE tenant_id = $1 AND space_id = $2 AND id = ANY($3::uuid[])"
            }
            BulkSessionAction::Move => unreachable!("move is handled above"),
        };
        let affected = sqlx::query(sql)
            .bind(tenant_id.into_inner())
            .bind(space_id.into_inner())
            .bind(&ids)
            .execute(tx.conn())
            .await?
            .rows_affected();
        if affected != ids.len() as u64 {
            return Err(StoreError::not_found("session", "selection"));
        }
        return Ok(affected);
    }

    if action == BulkSessionAction::Move {
        let roots = sqlx::query_scalar::<_, Uuid>(
            "SELECT id
               FROM sessions
              WHERE tenant_id = $1
                AND space_id = $2
                AND created_by_user_id = $3
                AND NOT temporary
                AND NOT group_chat
                AND parent_session_id IS NULL
                AND NOT locked
                AND ($4::uuid IS NULL OR project_id = $4)
                AND app_session_write_access(id)",
        )
        .bind(tenant_id.into_inner())
        .bind(space_id.into_inner())
        .bind(user_id.into_inner())
        .bind(project_id.map(ProjectId::into_inner))
        .fetch_all(tx.conn())
        .await?;
        move_session_families(
            tx,
            space_id,
            &roots,
            target_project_id.expect("move target validated above"),
        )
        .await?;
        return Ok(roots.len() as u64);
    }

    let sql = match action {
        BulkSessionAction::Archive => {
            "UPDATE sessions
                SET archived = true, updated_at = now()
              WHERE tenant_id = $1
                AND space_id = $2
                AND created_by_user_id = $3
                AND NOT temporary
                AND NOT group_chat
                AND parent_session_id IS NULL
                AND NOT locked
                AND ($4::uuid IS NULL OR project_id = $4)"
        }
        BulkSessionAction::Unarchive => {
            "UPDATE sessions
                SET archived = false, updated_at = now()
              WHERE tenant_id = $1
                AND space_id = $2
                AND created_by_user_id = $3
                AND NOT temporary
                AND NOT group_chat
                AND parent_session_id IS NULL
                AND NOT locked
                AND ($4::uuid IS NULL OR project_id = $4)"
        }
        BulkSessionAction::Pin => {
            "UPDATE sessions
                SET pinned = true, updated_at = now()
              WHERE tenant_id = $1
                AND space_id = $2
                AND created_by_user_id = $3
                AND NOT temporary
                AND NOT group_chat
                AND parent_session_id IS NULL
                AND NOT locked
                AND ($4::uuid IS NULL OR project_id = $4)"
        }
        BulkSessionAction::Unpin => {
            "UPDATE sessions
                SET pinned = false, updated_at = now()
              WHERE tenant_id = $1
                AND space_id = $2
                AND created_by_user_id = $3
                AND NOT temporary
                AND NOT group_chat
                AND parent_session_id IS NULL
                AND NOT locked
                AND ($4::uuid IS NULL OR project_id = $4)"
        }
        BulkSessionAction::Delete => {
            "DELETE FROM sessions
              WHERE tenant_id = $1
                AND space_id = $2
                AND created_by_user_id = $3
                AND NOT temporary
                AND NOT group_chat
                AND parent_session_id IS NULL
                AND NOT locked
                AND ($4::uuid IS NULL OR project_id = $4)"
        }
        BulkSessionAction::Move => unreachable!("move is handled above"),
    };
    let affected = sqlx::query(sql)
        .bind(tenant_id.into_inner())
        .bind(space_id.into_inner())
        .bind(user_id.into_inner())
        .bind(project_id.map(ProjectId::into_inner))
        .execute(tx.conn())
        .await?
        .rows_affected();
    Ok(affected)
}

/// Ensures every explicitly selected session is visible and writable.
async fn ensure_sessions_writable(
    tx: &mut TenantTx<'_>,
    space_id: SpaceId,
    ids: &[Uuid],
) -> Result<()> {
    let tenant_id = tx.tenant_id();
    let writable = sqlx::query_scalar::<_, i64>(
        "SELECT count(*)::bigint
           FROM sessions
          WHERE tenant_id = $1
            AND space_id = $2
            AND id = ANY($3::uuid[])
            AND app_session_write_access(id)",
    )
    .bind(tenant_id.into_inner())
    .bind(space_id.into_inner())
    .bind(ids)
    .fetch_one(tx.conn())
    .await?;
    if writable != ids.len() as i64 {
        return Err(StoreError::not_found("session", "selection"));
    }
    Ok(())
}

/// Moves every root and branch in the supplied root families.
async fn move_session_families(
    tx: &mut TenantTx<'_>,
    space_id: SpaceId,
    roots: &[Uuid],
    target_project_id: Option<ProjectId>,
) -> Result<u64> {
    if roots.is_empty() {
        return Ok(0);
    }
    let tenant_id = tx.tenant_id();
    let (family_size, writable, cross_space) = sqlx::query_as::<_, (i64, i64, i64)>(
        "SELECT count(*) FILTER (WHERE space_id = $2)::bigint,
                count(*) FILTER (
                    WHERE space_id = $2 AND app_session_write_access(id)
                )::bigint,
                count(*) FILTER (WHERE space_id <> $2)::bigint
           FROM sessions
          WHERE tenant_id = $1
            AND (id = ANY($3::uuid[]) OR parent_session_id = ANY($3::uuid[]))",
    )
    .bind(tenant_id.into_inner())
    .bind(space_id.into_inner())
    .bind(roots)
    .fetch_one(tx.conn())
    .await?;
    if cross_space != 0 || family_size != writable {
        return Err(StoreError::not_found("session", "selection"));
    }
    let moved = sqlx::query(
        "UPDATE sessions
            SET project_id = $4, updated_at = now()
          WHERE tenant_id = $1
            AND space_id = $2
            AND (id = ANY($3::uuid[]) OR parent_session_id = ANY($3::uuid[]))",
    )
    .bind(tenant_id.into_inner())
    .bind(space_id.into_inner())
    .bind(roots)
    .bind(target_project_id.map(ProjectId::into_inner))
    .execute(tx.conn())
    .await?
    .rows_affected();
    if moved < family_size as u64 {
        return Err(StoreError::not_found("session", "selection"));
    }
    Ok(moved)
}

/// Deletes temporary sessions that have not been updated since `before`.
///
/// Returns the number of deleted sessions. Normal chats are never touched.
pub async fn purge_temporary(
    tx: &mut TenantTx<'_>,
    before: chrono::DateTime<chrono::Utc>,
) -> Result<u64> {
    let tenant_id = tx.tenant_id();
    let deleted = sqlx::query(
        "DELETE FROM sessions AS s
          WHERE s.tenant_id = $1
            AND s.temporary
            AND s.updated_at < $2
            AND NOT EXISTS (
                SELECT 1
                  FROM space_settings AS settings
                 WHERE settings.tenant_id = s.tenant_id
                   AND settings.space_id = s.space_id
                   AND settings.legal_hold_enabled
            )",
    )
    .bind(tenant_id.into_inner())
    .bind(before)
    .execute(tx.conn())
    .await?
    .rows_affected();
    Ok(deleted)
}

/// Deletes non-temporary sessions of one space whose last update is older
/// than `before`.
pub async fn purge_older_than(
    tx: &mut TenantTx<'_>,
    space_id: SpaceId,
    before: chrono::DateTime<chrono::Utc>,
) -> Result<u64> {
    let tenant_id = tx.tenant_id();
    let deleted = sqlx::query(
        "DELETE FROM sessions AS s
          WHERE s.tenant_id = $1
            AND s.space_id = $2
            AND NOT s.temporary
            AND s.updated_at < $3
            AND NOT EXISTS (
                SELECT 1
                  FROM space_settings AS settings
                 WHERE settings.tenant_id = s.tenant_id
                   AND settings.space_id = s.space_id
                   AND settings.legal_hold_enabled
            )",
    )
    .bind(tenant_id.into_inner())
    .bind(space_id.into_inner())
    .bind(before)
    .execute(tx.conn())
    .await?
    .rows_affected();
    Ok(deleted)
}

/// Sets the title of a session and bumps `updated_at`.
pub async fn rename(tx: &mut TenantTx<'_>, id: SessionId, title: &str) -> Result<SessionRow> {
    let tenant_id = tx.tenant_id();

    let row = sqlx::query_as::<_, SessionRow>(
        "UPDATE sessions
            SET title = $3, updated_at = now()
          WHERE tenant_id = $1 AND id = $2
         RETURNING *",
    )
    .bind(tenant_id.into_inner())
    .bind(id.into_inner())
    .bind(title)
    .fetch_optional(tx.conn())
    .await?;

    row.ok_or_else(|| StoreError::not_found("session", id))
}

/// Sets the title only when the session still has no non-whitespace title.
///
/// This lets the worker generate a title without ever overwriting a title the
/// user or a previous run already assigned.
pub async fn set_title_if_empty(
    tx: &mut TenantTx<'_>,
    id: SessionId,
    title: &str,
) -> Result<Option<SessionRow>> {
    let tenant_id = tx.tenant_id();
    let row = sqlx::query_as::<_, SessionRow>(
        "UPDATE sessions
            SET title = $3, updated_at = now()
          WHERE tenant_id = $1
            AND id = $2
            AND btrim(title) = ''
         RETURNING *",
    )
    .bind(tenant_id.into_inner())
    .bind(id.into_inner())
    .bind(title)
    .fetch_optional(tx.conn())
    .await?;
    Ok(row)
}

/// Archives or restores a session and bumps `updated_at`.
pub async fn set_archived(
    tx: &mut TenantTx<'_>,
    id: SessionId,
    archived: bool,
) -> Result<SessionRow> {
    let tenant_id = tx.tenant_id();

    let row = sqlx::query_as::<_, SessionRow>(
        "UPDATE sessions
            SET archived = $3, updated_at = now()
          WHERE tenant_id = $1 AND id = $2
         RETURNING *",
    )
    .bind(tenant_id.into_inner())
    .bind(id.into_inner())
    .bind(archived)
    .fetch_optional(tx.conn())
    .await?;

    row.ok_or_else(|| StoreError::not_found("session", id))
}

/// Lists the caller's locked root conversations after an unlock grant.
pub async fn list_locked(
    tx: &mut TenantTx<'_>,
    space_id: SpaceId,
    limit: i64,
    offset: i64,
) -> Result<Vec<SessionRow>> {
    let tenant_id = tx.tenant_id();
    let rows = sqlx::query_as::<_, SessionRow>(
        "SELECT *
           FROM sessions
          WHERE tenant_id = $1
            AND space_id = $2
            AND locked
            AND NOT temporary
            AND parent_session_id IS NULL
          ORDER BY updated_at DESC, id
          LIMIT $3 OFFSET $4",
    )
    .bind(tenant_id.into_inner())
    .bind(space_id.into_inner())
    .bind(limit.clamp(1, MAX_LIST_LIMIT))
    .bind(offset.max(0))
    .fetch_all(tx.conn())
    .await?;
    Ok(rows)
}

/// Locks or unlocks one owned conversation family.
pub async fn set_family_locked(
    tx: &mut TenantTx<'_>,
    space_id: SpaceId,
    user_id: UserId,
    session_id: SessionId,
    locked: bool,
) -> Result<SessionRow> {
    let tenant_id = tx.tenant_id();
    let session = get(tx, session_id).await?;
    if session.space_id != space_id
        || session.created_by_user_id != Some(user_id)
        || session.temporary
        || session.group_chat
    {
        return Err(StoreError::not_found("session", session_id));
    }
    if locked && !locked_chat::configured(tx, user_id).await? {
        return Err(StoreError::Conflict(
            "configure a locked chat PIN before locking a conversation".to_owned(),
        ));
    }
    let root_id = session.parent_session_id.unwrap_or(session.id);
    let family_ids = sqlx::query_scalar::<_, Uuid>(
        "SELECT id
           FROM sessions
          WHERE tenant_id = $1
            AND (id = $2 OR parent_session_id = $2)",
    )
    .bind(tenant_id.into_inner())
    .bind(root_id.into_inner())
    .fetch_all(tx.conn())
    .await?;
    if !family_ids.contains(&root_id.into_inner()) {
        return Err(StoreError::not_found("session", root_id));
    }
    let mut root = get(tx, root_id).await?;
    if locked {
        sqlx::query(
            "UPDATE session_shares
                SET revoked_at = COALESCE(revoked_at, now())
              WHERE tenant_id = $1
                AND session_id = ANY($2::uuid[])
                AND revoked_at IS NULL",
        )
        .bind(tenant_id.into_inner())
        .bind(&family_ids)
        .execute(tx.conn())
        .await?;
        sqlx::query(
            "UPDATE artifact_shares
                SET revoked_at = COALESCE(revoked_at, now())
              WHERE tenant_id = $1
                AND artifact_id IN (
                    SELECT id FROM artifacts
                     WHERE tenant_id = $1 AND session_id = ANY($2::uuid[])
                )
                AND revoked_at IS NULL",
        )
        .bind(tenant_id.into_inner())
        .bind(&family_ids)
        .execute(tx.conn())
        .await?;
        sqlx::query(
            "DELETE FROM artifact_export_tokens
              WHERE tenant_id = $1
                AND artifact_id IN (
                    SELECT id FROM artifacts
                     WHERE tenant_id = $1 AND session_id = ANY($2::uuid[])
                )",
        )
        .bind(tenant_id.into_inner())
        .bind(&family_ids)
        .execute(tx.conn())
        .await?;
        sqlx::query(
            "DELETE FROM generated_media_tokens
              WHERE tenant_id = $1
                AND media_id IN (
                    SELECT id FROM generated_media
                     WHERE tenant_id = $1 AND session_id = ANY($2::uuid[])
                )",
        )
        .bind(tenant_id.into_inner())
        .bind(&family_ids)
        .execute(tx.conn())
        .await?;
        let links = family_ids
            .iter()
            .map(|id| format!("session:{id}"))
            .collect::<Vec<_>>();
        sqlx::query(
            "DELETE FROM notifications
              WHERE tenant_id = $1
                AND user_id = $2
                AND link = ANY($3::text[])",
        )
        .bind(tenant_id.into_inner())
        .bind(user_id.into_inner())
        .bind(&links)
        .execute(tx.conn())
        .await?;
    }
    let updated_at = Utc::now();
    if locked {
        sqlx::query("SELECT set_config('app.locked_chat_mutation', 'on', true)")
            .execute(tx.conn())
            .await?;
    }
    let changed = sqlx::query(
        "UPDATE sessions
            SET locked = $3,
                locked_at = $4,
                updated_at = $5
          WHERE tenant_id = $1
            AND id = ANY($2::uuid[])",
    )
    .bind(tenant_id.into_inner())
    .bind(&family_ids)
    .bind(locked)
    .bind(locked.then_some(updated_at))
    .bind(updated_at)
    .execute(tx.conn())
    .await?
    .rows_affected();
    if locked {
        sqlx::query("SELECT set_config('app.locked_chat_mutation', 'off', true)")
            .execute(tx.conn())
            .await?;
    }
    if changed == 0 {
        return Err(StoreError::not_found("session", root_id));
    }
    root.locked = locked;
    root.locked_at = locked.then_some(updated_at);
    root.updated_at = updated_at;
    Ok(root)
}

/// Makes sure `project_id` names a project of `space_id` in this tenant.
async fn ensure_project_in_space(
    tx: &mut TenantTx<'_>,
    project_id: ProjectId,
    space_id: SpaceId,
) -> Result<()> {
    let tenant_id = tx.tenant_id();
    let writable = sqlx::query_scalar::<_, bool>(
        "SELECT app_project_write_access(
                    p.id, p.visibility, p.created_by_user_id
                )
           FROM projects AS p
          WHERE p.tenant_id = $1
            AND p.id = $2
            AND p.space_id = $3",
    )
    .bind(tenant_id.into_inner())
    .bind(project_id.into_inner())
    .bind(space_id.into_inner())
    .fetch_optional(tx.conn())
    .await?;
    if !writable.unwrap_or(false) {
        return Err(StoreError::not_found("project", project_id));
    }

    Ok(())
}

/// Wraps `query` into an `ILIKE` pattern that matches it literally.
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

/// One participant of a group conversation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SessionParticipant {
    /// User identifier.
    pub user_id: UserId,
    /// Display name.
    pub display_name: String,
    /// Email address.
    pub email: String,
    /// `owner` or `member`.
    pub role: String,
}

/// Adds the creator as owner plus any space members to a group session.
///
/// Non-members of the session's space are silently ignored.
pub async fn add_participants(
    tx: &mut TenantTx<'_>,
    session_id: SessionId,
    space_id: SpaceId,
    owner_id: UserId,
    member_ids: &[UserId],
) -> Result<()> {
    let tenant_id = tx.tenant_id();
    let mut ordered = Vec::with_capacity(member_ids.len() + 1);
    ordered.push((owner_id, "owner"));
    for user_id in member_ids {
        if *user_id != owner_id && !ordered.iter().any(|(existing, _)| *existing == *user_id) {
            ordered.push((*user_id, "member"));
        }
    }
    for (user_id, role) in ordered {
        sqlx::query(
            "INSERT INTO session_participants
                 (id, tenant_id, space_id, session_id, user_id, role)
             SELECT $1, s.tenant_id, s.space_id, s.id, m.user_id, $6
               FROM sessions AS s
               JOIN memberships AS m
                 ON m.tenant_id = s.tenant_id
                AND m.space_id = s.space_id
                AND m.user_id = $5
              WHERE s.tenant_id = $2 AND s.id = $3 AND s.space_id = $4
             ON CONFLICT (tenant_id, session_id, user_id) DO NOTHING",
        )
        .bind(Uuid::new_v4())
        .bind(tenant_id.into_inner())
        .bind(session_id.into_inner())
        .bind(space_id.into_inner())
        .bind(user_id.into_inner())
        .bind(role)
        .execute(tx.conn())
        .await?;
    }
    Ok(())
}

/// Lists participants of a session, owner first.
pub async fn list_participants(
    tx: &mut TenantTx<'_>,
    session_id: SessionId,
) -> Result<Vec<SessionParticipant>> {
    let tenant_id = tx.tenant_id();
    let rows: Vec<(Uuid, String, String, String)> = sqlx::query_as(
        "SELECT p.user_id, u.display_name, u.email, p.role
           FROM session_participants AS p
           JOIN users AS u ON u.id = p.user_id
          WHERE p.tenant_id = $1 AND p.session_id = $2
          ORDER BY (p.role = 'owner') DESC, p.created_at, p.user_id",
    )
    .bind(tenant_id.into_inner())
    .bind(session_id.into_inner())
    .fetch_all(tx.conn())
    .await?;
    Ok(rows
        .into_iter()
        .map(|(user_id, display_name, email, role)| SessionParticipant {
            user_id: UserId::new(user_id),
            display_name,
            email,
            role,
        })
        .collect())
}

/// Removes one non-owner participant from a group session.
pub async fn remove_participant(
    tx: &mut TenantTx<'_>,
    session_id: SessionId,
    user_id: UserId,
) -> Result<bool> {
    let tenant_id = tx.tenant_id();
    let deleted = sqlx::query(
        "DELETE FROM session_participants
          WHERE tenant_id = $1 AND session_id = $2 AND user_id = $3 AND role <> 'owner'",
    )
    .bind(tenant_id.into_inner())
    .bind(session_id.into_inner())
    .bind(user_id.into_inner())
    .execute(tx.conn())
    .await?
    .rows_affected();
    Ok(deleted > 0)
}

/// Copies participants from a source session into a branch.
pub async fn copy_participants(
    tx: &mut TenantTx<'_>,
    source_session_id: SessionId,
    target_session_id: SessionId,
) -> Result<()> {
    let tenant_id = tx.tenant_id();
    let rows: Vec<(Uuid, String)> = sqlx::query_as(
        "SELECT user_id, role
           FROM session_participants
          WHERE tenant_id = $1 AND session_id = $2",
    )
    .bind(tenant_id.into_inner())
    .bind(source_session_id.into_inner())
    .fetch_all(tx.conn())
    .await?;
    for (user_id, role) in rows {
        sqlx::query(
            "INSERT INTO session_participants
                 (id, tenant_id, space_id, session_id, user_id, role)
             SELECT $1, s.tenant_id, s.space_id, s.id, $4, $5
               FROM sessions AS s
              WHERE s.tenant_id = $2 AND s.id = $3
             ON CONFLICT (tenant_id, session_id, user_id) DO NOTHING",
        )
        .bind(Uuid::new_v4())
        .bind(tenant_id.into_inner())
        .bind(target_session_id.into_inner())
        .bind(user_id)
        .bind(role)
        .execute(tx.conn())
        .await?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn like_pattern_wraps_and_escapes_wildcards() {
        assert_eq!(like_pattern("hello"), "%hello%");
        assert_eq!(like_pattern("50%"), "%50\\%%");
        assert_eq!(like_pattern("a_b"), "%a\\_b%");
        assert_eq!(like_pattern("back\\slash"), "%back\\\\slash%");
    }

    #[test]
    fn the_search_statement_filters_on_archived_and_project() {
        // A search must honour the same project and archived filters as the
        // session list, otherwise it leaks archived sessions of other projects.
        assert!(
            SEARCH_SQL.contains("AND ($3::uuid IS NULL OR project_id = $3)"),
            "search must filter on project_id"
        );
        assert!(
            SEARCH_SQL.contains("AND archived = $4"),
            "search must filter on archived"
        );
        assert!(
            SEARCH_SQL.contains(r"title ILIKE $5 ESCAPE '\'"),
            "search must still match the title literally"
        );
        assert!(
            SEARCH_SQL.contains("LATERAL jsonb_array_elements(m.parts)"),
            "search must also inspect persisted message parts"
        );
        assert!(
            SEARCH_SQL.contains("AND NOT temporary"),
            "search must hide temporary chats"
        );
        assert!(
            SEARCH_SQL.contains("AND NOT locked"),
            "search must hide locked chats even while unlocked"
        );
    }
}
