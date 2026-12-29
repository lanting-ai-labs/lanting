//! Generated media blobs (video, audio, images) addressed by bearer tokens.
//!
//! Callers generate a 256-bit random token, store only its SHA-256 digest, and
//! put the token in the URL embedded in a chat message. The public lookup is
//! intentionally the only query that runs before a tenant is known.

use lanting_types::{RunId, SessionId, SpaceId};
use uuid::Uuid;

use crate::Store;
use crate::error::{Result, StoreError};
use crate::models::GeneratedMediaRow;
use crate::tx::TenantTx;

/// Fields required to persist one generated media blob.
#[derive(Clone, Debug)]
pub struct NewGeneratedMedia<'a> {
    /// Space that generated the media.
    pub space_id: SpaceId,
    /// Session that generated the media, when tied to a conversation.
    pub session_id: Option<SessionId>,
    /// Run that generated the media, when known.
    pub run_id: Option<RunId>,
    /// `image`, `video` or `audio`.
    pub kind: &'a str,
    /// MIME type of `bytes`.
    pub mime: &'a str,
    /// Encoded media bytes.
    pub bytes: &'a [u8],
    /// SHA-256 hex digest of the public media token.
    pub token_hash: &'a str,
    /// Provider that produced the media, when known.
    pub provider: Option<&'a str>,
    /// Upstream job or clip identifier, when known.
    pub provider_id: Option<&'a str>,
    /// Upstream model identifier, when known.
    pub model: Option<&'a str>,
}

/// Resolved media payload served for a public token.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GeneratedMediaContent {
    /// MIME type to send in `Content-Type`.
    pub mime: String,
    /// Stored media bytes.
    pub bytes: Vec<u8>,
}

/// Stores a generated media blob after checking the session belongs to the
/// caller's space.
pub async fn create(
    tx: &mut TenantTx<'_>,
    new: NewGeneratedMedia<'_>,
) -> Result<GeneratedMediaRow> {
    let tenant_id = tx.tenant_id();
    let id = Uuid::new_v4();
    let byte_size = i32::try_from(new.bytes.len())
        .map_err(|_| StoreError::Conflict("generated media is too large".to_owned()))?;
    let row = sqlx::query_as::<_, GeneratedMediaRow>(
        "INSERT INTO generated_media
             (id, tenant_id, space_id, session_id, run_id, kind, mime, byte_size,
              bytes, token_hash, provider, provider_id, model)
         SELECT $1, $2, sp.id, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13
           FROM spaces AS sp
          WHERE sp.tenant_id = $2
            AND sp.id = $3
            AND (
                $4::uuid IS NULL
                OR EXISTS (
                    SELECT 1 FROM sessions AS s
                     WHERE s.tenant_id = $2
                       AND s.space_id = $3
                       AND s.id = $4
                )
            )
         RETURNING *",
    )
    .bind(id)
    .bind(tenant_id.into_inner())
    .bind(new.space_id.into_inner())
    .bind(new.session_id.map(SessionId::into_inner))
    .bind(new.run_id.map(RunId::into_inner))
    .bind(new.kind)
    .bind(new.mime)
    .bind(byte_size)
    .bind(new.bytes)
    .bind(new.token_hash)
    .bind(new.provider)
    .bind(new.provider_id)
    .bind(new.model)
    .fetch_optional(tx.conn())
    .await?;
    row.ok_or_else(|| match new.session_id {
        Some(session_id) => StoreError::not_found("session", session_id),
        None => StoreError::not_found("space", new.space_id),
    })
}

impl Store {
    /// Resolves a generated media blob by the SHA-256 digest of its token.
    pub async fn lookup_generated_media(
        &self,
        token_hash: &str,
    ) -> Result<Option<GeneratedMediaContent>> {
        let row = sqlx::query_as::<_, (String, Vec<u8>)>(
            "SELECT m.mime, m.bytes
               FROM generated_media AS m
              WHERE m.token_hash = $1
                 OR EXISTS (
                     SELECT 1 FROM generated_media_tokens AS t
                      WHERE t.token_hash = $1 AND t.media_id = m.id
                 )",
        )
        .bind(token_hash)
        .fetch_optional(&self.pool)
        .await?;
        Ok(row.map(|(mime, bytes)| GeneratedMediaContent { mime, bytes }))
    }
}

/// Lists generated media metadata of one space, newest first.
pub async fn list_for_space(
    tx: &mut TenantTx<'_>,
    space_id: SpaceId,
    session_id: Option<SessionId>,
    limit: i64,
) -> Result<Vec<GeneratedMediaRow>> {
    let tenant_id = tx.tenant_id();
    let rows = sqlx::query_as::<_, GeneratedMediaRow>(
        "SELECT * FROM generated_media
          WHERE tenant_id = $1
            AND space_id = $2
            AND ($3::uuid IS NULL OR session_id = $3)
            AND (
                $3::uuid IS NOT NULL
                OR session_id IS NULL
                OR EXISTS (
                    SELECT 1 FROM sessions AS s
                     WHERE s.tenant_id = generated_media.tenant_id
                       AND s.id = generated_media.session_id
                       AND NOT s.locked
                )
            )
          ORDER BY created_at DESC, id DESC
          LIMIT $4",
    )
    .bind(tenant_id.into_inner())
    .bind(space_id.into_inner())
    .bind(session_id.map(SessionId::into_inner))
    .bind(limit.clamp(1, 200))
    .fetch_all(tx.conn())
    .await?;
    Ok(rows)
}

/// Mints a fresh library token for one media row in the caller's space.
///
/// Previous library tokens of the same media row are revoked so the token
/// table stays bounded; the original message URL in `generated_media` keeps
/// working regardless.
pub async fn mint_token(
    tx: &mut TenantTx<'_>,
    space_id: SpaceId,
    media_id: Uuid,
    token_hash: &str,
) -> Result<bool> {
    let tenant_id = tx.tenant_id();
    sqlx::query(
        "DELETE FROM generated_media_tokens
          WHERE tenant_id = $1 AND media_id = $2",
    )
    .bind(tenant_id.into_inner())
    .bind(media_id)
    .execute(tx.conn())
    .await?;
    let inserted = sqlx::query(
        "INSERT INTO generated_media_tokens (token_hash, media_id, tenant_id, space_id)
         SELECT $3, m.id, m.tenant_id, m.space_id
           FROM generated_media AS m
          WHERE m.tenant_id = $1 AND m.space_id = $2 AND m.id = $4",
    )
    .bind(tenant_id.into_inner())
    .bind(space_id.into_inner())
    .bind(token_hash)
    .bind(media_id)
    .execute(tx.conn())
    .await?
    .rows_affected();
    Ok(inserted > 0)
}

/// Returns the latest video's `(provider, provider_id)` in one conversation.
pub async fn latest_video_provider(
    tx: &mut TenantTx<'_>,
    space_id: SpaceId,
    session_id: SessionId,
) -> Result<Option<(String, String)>> {
    let tenant_id = tx.tenant_id();
    let row = sqlx::query_as::<_, (String, String)>(
        "SELECT provider, provider_id
           FROM generated_media
          WHERE tenant_id = $1
            AND space_id = $2
            AND session_id = $3
            AND kind = 'video'
            AND provider IS NOT NULL
            AND provider_id IS NOT NULL
          ORDER BY created_at DESC, id DESC
          LIMIT 1",
    )
    .bind(tenant_id.into_inner())
    .bind(space_id.into_inner())
    .bind(session_id.into_inner())
    .fetch_optional(tx.conn())
    .await?;
    Ok(row)
}
