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
              bytes, token_hash)
         SELECT $1, $2, sp.id, $4, $5, $6, $7, $8, $9, $10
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
            "SELECT mime, bytes FROM generated_media WHERE token_hash = $1",
        )
        .bind(token_hash)
        .fetch_optional(&self.pool)
        .await?;
        Ok(row.map(|(mime, bytes)| GeneratedMediaContent { mime, bytes }))
    }
}
