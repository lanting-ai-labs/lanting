//! Persistent editable artifacts shown in the client canvas.

use lanting_types::{MessageId, RunId, SessionId, SpaceId, UserId};
use uuid::Uuid;

use crate::error::{Result, StoreError};
use crate::models::ArtifactRow;
use crate::tx::TenantTx;

/// Fields required to create an artifact.
#[derive(Clone, Debug)]
pub struct NewArtifact<'a> {
    /// Space containing the artifact.
    pub space_id: SpaceId,
    /// Session containing the artifact.
    pub session_id: SessionId,
    /// Run that produced the artifact.
    pub run_id: Option<RunId>,
    /// Source chat message.
    pub message_id: Option<MessageId>,
    /// Creating user, when known.
    pub user_id: Option<UserId>,
    /// Display title.
    pub title: &'a str,
    /// `document` or `code`.
    pub kind: &'a str,
    /// Language or syntax hint.
    pub language: &'a str,
    /// Initial content.
    pub content: &'a str,
}

/// Partial update of an artifact.
#[derive(Clone, Debug, Default)]
pub struct ArtifactPatch<'a> {
    /// New title.
    pub title: Option<&'a str>,
    /// New language hint.
    pub language: Option<&'a str>,
    /// New content.
    pub content: Option<&'a str>,
}

/// Lists artifacts of one session in the caller's space.
pub async fn list_for_session(
    tx: &mut TenantTx<'_>,
    space_id: SpaceId,
    session_id: SessionId,
) -> Result<Vec<ArtifactRow>> {
    let tenant_id = tx.tenant_id();
    let rows = sqlx::query_as::<_, ArtifactRow>(
        "SELECT * FROM artifacts
          WHERE tenant_id = $1 AND space_id = $2 AND session_id = $3
          ORDER BY updated_at DESC, id",
    )
    .bind(tenant_id.into_inner())
    .bind(space_id.into_inner())
    .bind(session_id.into_inner())
    .fetch_all(tx.conn())
    .await?;
    Ok(rows)
}

/// Loads one artifact in the current tenant.
pub async fn get(tx: &mut TenantTx<'_>, id: Uuid) -> Result<ArtifactRow> {
    let tenant_id = tx.tenant_id();
    let row = sqlx::query_as::<_, ArtifactRow>(
        "SELECT * FROM artifacts WHERE tenant_id = $1 AND id = $2",
    )
    .bind(tenant_id.into_inner())
    .bind(id)
    .fetch_optional(tx.conn())
    .await?;
    row.ok_or_else(|| StoreError::not_found("artifact", id))
}

/// Creates an artifact after checking the session and optional message belong
/// to the caller's space.
pub async fn create(tx: &mut TenantTx<'_>, new: NewArtifact<'_>) -> Result<ArtifactRow> {
    let tenant_id = tx.tenant_id();
    let id = Uuid::new_v4();
    let row = sqlx::query_as::<_, ArtifactRow>(
        "INSERT INTO artifacts
             (id, tenant_id, space_id, session_id, run_id, message_id, user_id,
              title, kind, language, content)
         SELECT $1, $2, s.space_id, s.id, $4, $5, $6, $7, $8, $9, $10
           FROM sessions AS s
          WHERE s.tenant_id = $2
            AND s.space_id = $3
            AND s.id = $11
            AND (
                $5::uuid IS NULL
                OR EXISTS (
                    SELECT 1 FROM messages AS m
                     WHERE m.tenant_id = $2
                       AND m.session_id = s.id
                       AND m.id = $5
                )
            )
         RETURNING *",
    )
    .bind(id)
    .bind(tenant_id.into_inner())
    .bind(new.space_id.into_inner())
    .bind(new.run_id.map(RunId::into_inner))
    .bind(new.message_id.map(MessageId::into_inner))
    .bind(new.user_id.map(UserId::into_inner))
    .bind(new.title)
    .bind(new.kind)
    .bind(new.language)
    .bind(new.content)
    .bind(new.session_id.into_inner())
    .fetch_optional(tx.conn())
    .await?;
    row.ok_or_else(|| StoreError::not_found("session", new.session_id))
}

/// Updates an artifact and increments its version.
pub async fn update(
    tx: &mut TenantTx<'_>,
    space_id: SpaceId,
    id: Uuid,
    patch: ArtifactPatch<'_>,
) -> Result<ArtifactRow> {
    let tenant_id = tx.tenant_id();
    let row = sqlx::query_as::<_, ArtifactRow>(
        "UPDATE artifacts
            SET title = COALESCE($4, title),
                language = COALESCE($5, language),
                content = COALESCE($6, content),
                version = version + 1,
                updated_at = now()
          WHERE tenant_id = $1 AND space_id = $2 AND id = $3
         RETURNING *",
    )
    .bind(tenant_id.into_inner())
    .bind(space_id.into_inner())
    .bind(id)
    .bind(patch.title)
    .bind(patch.language)
    .bind(patch.content)
    .fetch_optional(tx.conn())
    .await?;
    row.ok_or_else(|| StoreError::not_found("artifact", id))
}

/// Deletes one artifact.
pub async fn delete(tx: &mut TenantTx<'_>, space_id: SpaceId, id: Uuid) -> Result<()> {
    let tenant_id = tx.tenant_id();
    let deleted = sqlx::query(
        "DELETE FROM artifacts
          WHERE tenant_id = $1 AND space_id = $2 AND id = $3",
    )
    .bind(tenant_id.into_inner())
    .bind(space_id.into_inner())
    .bind(id)
    .execute(tx.conn())
    .await?
    .rows_affected();
    if deleted == 0 {
        return Err(StoreError::not_found("artifact", id));
    }
    Ok(())
}
