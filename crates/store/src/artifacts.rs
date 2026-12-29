//! Persistent editable artifacts shown in the client canvas.

use lanting_types::{MessageId, RunId, SessionId, SpaceId, UserId};
use uuid::Uuid;

use crate::error::{Result, StoreError};
use crate::merge::merge_text;
use crate::models::{ArtifactRow, ArtifactVersionRow};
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
    /// User performing the update, when known.
    pub user_id: Option<UserId>,
}

/// Result of applying one collaborative edit.
#[derive(Clone, Debug)]
pub struct CollabEditResult {
    /// Artifact after the edit.
    pub artifact: ArtifactRow,
    /// Existing edits replaced because the incoming edit overlapped them.
    pub overlapping: usize,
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

/// Lists every artifact of one space for account export.
pub async fn list_for_space(tx: &mut TenantTx<'_>, space_id: SpaceId) -> Result<Vec<ArtifactRow>> {
    let tenant_id = tx.tenant_id();
    let rows = sqlx::query_as::<_, ArtifactRow>(
        "SELECT * FROM artifacts
          WHERE tenant_id = $1 AND space_id = $2
            AND EXISTS (
                SELECT 1 FROM sessions AS s
                 WHERE s.tenant_id = artifacts.tenant_id
                   AND s.id = artifacts.session_id
                   AND NOT s.locked
            )
          ORDER BY updated_at DESC, id",
    )
    .bind(tenant_id.into_inner())
    .bind(space_id.into_inner())
    .fetch_all(tx.conn())
    .await?;
    Ok(rows)
}

/// Lists every artifact visible to the caller for personal-data export.
pub async fn list_for_export(tx: &mut TenantTx<'_>, space_id: SpaceId) -> Result<Vec<ArtifactRow>> {
    let tenant_id = tx.tenant_id();
    let rows = sqlx::query_as::<_, ArtifactRow>(
        "SELECT * FROM artifacts
          WHERE tenant_id = $1 AND space_id = $2
          ORDER BY updated_at DESC, id",
    )
    .bind(tenant_id.into_inner())
    .bind(space_id.into_inner())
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

/// Returns whether the current transaction actor may edit an artifact.
pub async fn can_write(tx: &mut TenantTx<'_>, space_id: SpaceId, id: Uuid) -> Result<bool> {
    let tenant_id = tx.tenant_id();
    let can_write = sqlx::query_scalar::<_, bool>(
        "SELECT app_session_write_access(session_id)
           FROM artifacts
          WHERE tenant_id = $1 AND space_id = $2 AND id = $3",
    )
    .bind(tenant_id.into_inner())
    .bind(space_id.into_inner())
    .bind(id)
    .fetch_optional(tx.conn())
    .await?;
    can_write.ok_or_else(|| StoreError::not_found("artifact", id))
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
    let row = row.ok_or_else(|| StoreError::not_found("session", new.session_id))?;
    insert_version(tx, &row, new.user_id).await?;
    Ok(row)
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
    let row = row.ok_or_else(|| StoreError::not_found("artifact", id))?;
    insert_version(tx, &row, patch.user_id).await?;
    Ok(row)
}

/// Applies a collaborative edit based on `base_version`.
///
/// The artifact row is locked for the duration of the transaction, so
/// concurrent edits serialize on the row. When another edit landed after
/// `base_version`, both texts are merged character by character: disjoint
/// changes both survive and an overlapping incoming change wins.
pub async fn apply_collaborative_edit(
    tx: &mut TenantTx<'_>,
    space_id: SpaceId,
    id: Uuid,
    base_version: i32,
    patch: ArtifactPatch<'_>,
) -> Result<CollabEditResult> {
    let tenant_id = tx.tenant_id();
    let current = sqlx::query_as::<_, ArtifactRow>(
        "SELECT * FROM artifacts
          WHERE tenant_id = $1 AND space_id = $2 AND id = $3
          FOR UPDATE",
    )
    .bind(tenant_id.into_inner())
    .bind(space_id.into_inner())
    .bind(id)
    .fetch_optional(tx.conn())
    .await?
    .ok_or_else(|| StoreError::not_found("artifact", id))?;

    let exact = base_version == current.version;
    let base = if exact {
        None
    } else {
        sqlx::query_as::<_, ArtifactVersionRow>(
            "SELECT * FROM artifact_versions
              WHERE tenant_id = $1 AND space_id = $2 AND artifact_id = $3 AND version = $4",
        )
        .bind(tenant_id.into_inner())
        .bind(space_id.into_inner())
        .bind(id)
        .bind(base_version)
        .fetch_optional(tx.conn())
        .await?
    };
    let (title, title_overlap) = merge_field(
        base.as_ref().map(|row| row.title.as_str()),
        &current.title,
        patch.title,
        exact,
    );
    let (language, language_overlap) = merge_field(
        base.as_ref().map(|row| row.language.as_str()),
        &current.language,
        patch.language,
        exact,
    );
    let (content, content_overlap) = merge_field(
        base.as_ref().map(|row| row.content.as_str()),
        &current.content,
        patch.content,
        exact,
    );
    let overlapping = title_overlap + language_overlap + content_overlap;
    if title == current.title && language == current.language && content == current.content {
        return Ok(CollabEditResult {
            artifact: current,
            overlapping,
        });
    }
    let next_version = current.version + 1;
    let row = sqlx::query_as::<_, ArtifactRow>(
        "UPDATE artifacts
            SET title = $4,
                language = $5,
                content = $6,
                version = $7,
                updated_at = now()
          WHERE tenant_id = $1 AND space_id = $2 AND id = $3
         RETURNING *",
    )
    .bind(tenant_id.into_inner())
    .bind(space_id.into_inner())
    .bind(id)
    .bind(&title)
    .bind(&language)
    .bind(&content)
    .bind(next_version)
    .fetch_one(tx.conn())
    .await?;
    insert_version(tx, &row, patch.user_id).await?;
    Ok(CollabEditResult {
        artifact: row,
        overlapping,
    })
}

/// Lists the stored revisions of one artifact, newest first.
pub async fn list_versions(
    tx: &mut TenantTx<'_>,
    space_id: SpaceId,
    id: Uuid,
) -> Result<Vec<ArtifactVersionRow>> {
    let tenant_id = tx.tenant_id();
    let rows = sqlx::query_as::<_, ArtifactVersionRow>(
        "SELECT v.*
           FROM artifact_versions AS v
           JOIN artifacts AS a ON a.id = v.artifact_id
          WHERE v.tenant_id = $1
            AND v.space_id = $2
            AND v.artifact_id = $3
            AND a.tenant_id = $1
            AND a.space_id = $2
          ORDER BY v.version DESC
          LIMIT 100",
    )
    .bind(tenant_id.into_inner())
    .bind(space_id.into_inner())
    .bind(id)
    .fetch_all(tx.conn())
    .await?;
    Ok(rows)
}

/// Restores an earlier revision as a new latest version.
///
/// The artifact row is locked while the target revision is copied so a
/// concurrent edit cannot interleave and reuse the same version number.
pub async fn restore_version(
    tx: &mut TenantTx<'_>,
    space_id: SpaceId,
    id: Uuid,
    version: i32,
    user_id: Option<UserId>,
) -> Result<ArtifactRow> {
    let tenant_id = tx.tenant_id();
    let current = sqlx::query_as::<_, ArtifactRow>(
        "SELECT * FROM artifacts
          WHERE tenant_id = $1 AND space_id = $2 AND id = $3
          FOR UPDATE",
    )
    .bind(tenant_id.into_inner())
    .bind(space_id.into_inner())
    .bind(id)
    .fetch_optional(tx.conn())
    .await?
    .ok_or_else(|| StoreError::not_found("artifact", id))?;
    let target = sqlx::query_as::<_, ArtifactVersionRow>(
        "SELECT *
           FROM artifact_versions
          WHERE tenant_id = $1 AND space_id = $2 AND artifact_id = $3 AND version = $4",
    )
    .bind(tenant_id.into_inner())
    .bind(space_id.into_inner())
    .bind(id)
    .bind(version)
    .fetch_optional(tx.conn())
    .await?
    .ok_or_else(|| StoreError::not_found("artifact_version", version))?;
    let next_version = current.version + 1;
    let row = sqlx::query_as::<_, ArtifactRow>(
        "UPDATE artifacts
            SET title = $4,
                language = $5,
                content = $6,
                version = $7,
                updated_at = now()
          WHERE tenant_id = $1 AND space_id = $2 AND id = $3
         RETURNING *",
    )
    .bind(tenant_id.into_inner())
    .bind(space_id.into_inner())
    .bind(id)
    .bind(&target.title)
    .bind(&target.language)
    .bind(&target.content)
    .bind(next_version)
    .fetch_one(tx.conn())
    .await?;
    insert_version(tx, &row, user_id).await?;
    Ok(row)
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

fn merge_field(
    base: Option<&str>,
    current: &str,
    incoming: Option<&str>,
    exact: bool,
) -> (String, usize) {
    let Some(incoming) = incoming else {
        return (current.to_owned(), 0);
    };
    if incoming == current {
        return (current.to_owned(), 0);
    }
    if exact {
        return (incoming.to_owned(), 0);
    }
    let Some(base) = base else {
        return (incoming.to_owned(), 0);
    };
    if incoming == base {
        return (current.to_owned(), 0);
    }
    if current == base {
        return (incoming.to_owned(), 0);
    }
    let merged = merge_text(base, current, incoming);
    (merged.text, merged.overlapping)
}

async fn insert_version(
    tx: &mut TenantTx<'_>,
    artifact: &ArtifactRow,
    user_id: Option<UserId>,
) -> Result<()> {
    sqlx::query(
        "INSERT INTO artifact_versions
             (artifact_id, version, tenant_id, space_id, title, language, content,
              created_by_user_id, created_at)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)",
    )
    .bind(artifact.id)
    .bind(artifact.version)
    .bind(artifact.tenant_id.into_inner())
    .bind(artifact.space_id.into_inner())
    .bind(&artifact.title)
    .bind(&artifact.language)
    .bind(&artifact.content)
    .bind(user_id.map(UserId::into_inner))
    .bind(artifact.updated_at)
    .execute(tx.conn())
    .await?;
    Ok(())
}
