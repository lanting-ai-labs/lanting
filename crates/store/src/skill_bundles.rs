//! Immutable skill bundle revisions and file access.

use chrono::{DateTime, Utc};
use lanting_types::{TenantId, UserId};
use serde::Serialize;
use sha2::{Digest, Sha256};
use sqlx::FromRow;
use uuid::Uuid;

use crate::error::{Result, StoreError};
use crate::{SkillId, Store};

/// Metadata for one file in a skill revision.
#[derive(Clone, Debug, Serialize, FromRow)]
pub struct SkillFileRow {
    pub path: String,
    pub kind: String,
    pub mime: String,
    pub size_bytes: i64,
    pub sha256: String,
}

/// A complete file supplied while importing a skill.
#[derive(Clone, Debug)]
pub struct SkillBundleFile {
    pub path: String,
    pub mime: String,
    pub kind: String,
    pub content: Vec<u8>,
}

/// File metadata plus raw bytes.
#[derive(Clone, Debug)]
pub struct SkillFileContent {
    pub metadata: SkillFileRow,
    pub content: Vec<u8>,
    pub revision: i32,
    pub created_at: DateTime<Utc>,
}

fn classify(path: &str, bytes: &[u8]) -> (&'static str, &'static str) {
    let lower = path.to_ascii_lowercase();
    if lower.ends_with(".md")
        || lower.ends_with(".txt")
        || lower.ends_with(".json")
        || lower.ends_with(".yaml")
        || lower.ends_with(".yml")
        || lower.ends_with(".toml")
        || lower.ends_with(".rs")
        || lower.ends_with(".ts")
        || lower.ends_with(".tsx")
        || lower.ends_with(".js")
        || lower.ends_with(".py")
        || lower.ends_with(".sh")
        || std::str::from_utf8(bytes).is_ok()
    {
        ("text", "text/plain; charset=utf-8")
    } else if lower.ends_with(".png") {
        ("image", "image/png")
    } else if lower.ends_with(".jpg") || lower.ends_with(".jpeg") {
        ("image", "image/jpeg")
    } else if lower.ends_with(".webp") {
        ("image", "image/webp")
    } else if lower.ends_with(".pdf") {
        ("pdf", "application/pdf")
    } else {
        ("binary", "application/octet-stream")
    }
}

fn validate_path(path: &str) -> Result<String> {
    let normalized = path.replace('\\', "/");
    if normalized.is_empty()
        || normalized.starts_with('/')
        || normalized.contains('\0')
        || normalized
            .split('/')
            .any(|part| part.is_empty() || part == "." || part == "..")
    {
        return Err(StoreError::Conflict(format!(
            "unsafe skill file path {path:?}"
        )));
    }
    Ok(normalized)
}

impl Store {
    /// Appends a complete bundle as the next immutable skill revision.
    pub async fn append_skill_bundle(
        &self,
        tenant_id: TenantId,
        skill_id: SkillId,
        user_id: UserId,
        files: Vec<SkillBundleFile>,
    ) -> Result<Uuid> {
        if files.is_empty() || files.len() > 256 {
            return Err(StoreError::Conflict(
                "a skill bundle must contain 1..256 files".to_owned(),
            ));
        }
        let total = files.iter().map(|file| file.content.len()).sum::<usize>();
        if total > 20 * 1024 * 1024
            || files
                .iter()
                .any(|file| file.content.len() > 5 * 1024 * 1024)
        {
            return Err(StoreError::Conflict(
                "skill bundle exceeds the file size limit".to_owned(),
            ));
        }
        let mut tx = self.begin_tenant(tenant_id).await?;
        let exists: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM skills WHERE tenant_id = $1 AND id = $2)",
        )
        .bind(tenant_id.into_inner())
        .bind(skill_id.into_inner())
        .fetch_one(tx.conn())
        .await?;
        if !exists {
            return Err(StoreError::not_found("skill", skill_id));
        }
        let revision: i32 = sqlx::query_scalar(
            "SELECT COALESCE(max(revision), 0) + 1
               FROM skill_revisions
              WHERE tenant_id = $1 AND skill_id = $2",
        )
        .bind(tenant_id.into_inner())
        .bind(skill_id.into_inner())
        .fetch_one(tx.conn())
        .await?;
        let revision_id = Uuid::new_v4();
        sqlx::query(
            "INSERT INTO skill_revisions
                 (id, tenant_id, skill_id, revision, created_by)
             VALUES ($1, $2, $3, $4, $5)",
        )
        .bind(revision_id)
        .bind(tenant_id.into_inner())
        .bind(skill_id.into_inner())
        .bind(revision)
        .bind(user_id.into_inner())
        .execute(tx.conn())
        .await?;
        let mut seen = std::collections::HashSet::new();
        for file in files {
            let path = validate_path(&file.path)?;
            if !seen.insert(path.clone()) {
                return Err(StoreError::Conflict(format!(
                    "duplicate skill file {path:?}"
                )));
            }
            let (kind, default_mime) = classify(&path, &file.content);
            let kind = if file.kind.is_empty() {
                kind
            } else {
                &file.kind
            };
            let mime = if file.mime.is_empty() {
                default_mime
            } else {
                &file.mime
            };
            let digest = hex::encode(Sha256::digest(&file.content));
            sqlx::query(
                "INSERT INTO skill_files
                     (revision_id, tenant_id, path, kind, mime, size_bytes, sha256, content)
                 VALUES ($1, $2, $3, $4, $5, $6, $7, $8)",
            )
            .bind(revision_id)
            .bind(tenant_id.into_inner())
            .bind(&path)
            .bind(kind)
            .bind(mime)
            .bind(file.content.len() as i64)
            .bind(digest)
            .bind(&file.content)
            .execute(tx.conn())
            .await?;
        }
        sqlx::query(
            "UPDATE skills
                SET current_revision_id = $3, updated_at = now()
              WHERE tenant_id = $1 AND id = $2",
        )
        .bind(tenant_id.into_inner())
        .bind(skill_id.into_inner())
        .bind(revision_id)
        .execute(tx.conn())
        .await?;
        tx.commit().await?;
        Ok(revision_id)
    }

    /// Updates SKILL.md by copying all other files into a new revision.
    pub async fn append_skill_instructions(
        &self,
        tenant_id: TenantId,
        skill_id: SkillId,
        user_id: UserId,
        body: &str,
    ) -> Result<Uuid> {
        let mut tx = self.begin_tenant(tenant_id).await?;
        let current: Option<Uuid> = sqlx::query_scalar(
            "SELECT current_revision_id FROM skills WHERE tenant_id = $1 AND id = $2",
        )
        .bind(tenant_id.into_inner())
        .bind(skill_id.into_inner())
        .fetch_optional(tx.conn())
        .await?
        .flatten();
        let current = current.ok_or_else(|| StoreError::not_found("skill", skill_id))?;
        let revision: i32 = sqlx::query_scalar(
            "SELECT COALESCE(max(revision), 0) + 1
               FROM skill_revisions
              WHERE tenant_id = $1 AND skill_id = $2",
        )
        .bind(tenant_id.into_inner())
        .bind(skill_id.into_inner())
        .fetch_one(tx.conn())
        .await?;
        let revision_id = Uuid::new_v4();
        sqlx::query(
            "INSERT INTO skill_revisions
                 (id, tenant_id, skill_id, revision, created_by)
             VALUES ($1, $2, $3, $4, $5)",
        )
        .bind(revision_id)
        .bind(tenant_id.into_inner())
        .bind(skill_id.into_inner())
        .bind(revision)
        .bind(user_id.into_inner())
        .execute(tx.conn())
        .await?;
        let bytes = body.as_bytes();
        let digest = hex::encode(Sha256::digest(bytes));
        sqlx::query(
            "INSERT INTO skill_files
                 (revision_id, tenant_id, path, kind, mime, size_bytes, sha256, content)
             SELECT $1, tenant_id, path, kind, mime,
                    CASE WHEN path = 'SKILL.md' THEN $4 ELSE size_bytes END,
                    CASE WHEN path = 'SKILL.md' THEN $5 ELSE sha256 END,
                    CASE WHEN path = 'SKILL.md' THEN $6 ELSE content END
               FROM skill_files
              WHERE tenant_id = $2 AND revision_id = $3",
        )
        .bind(revision_id)
        .bind(tenant_id.into_inner())
        .bind(current)
        .bind(bytes.len() as i64)
        .bind(digest)
        .bind(bytes)
        .execute(tx.conn())
        .await?;
        sqlx::query(
            "UPDATE skills
                SET body = $3, current_revision_id = $4, updated_at = now()
              WHERE tenant_id = $1 AND id = $2",
        )
        .bind(tenant_id.into_inner())
        .bind(skill_id.into_inner())
        .bind(body)
        .bind(revision_id)
        .execute(tx.conn())
        .await?;
        tx.commit().await?;
        Ok(revision_id)
    }

    /// Lists files in the current revision, sorted as a directory tree.
    pub async fn list_skill_files(
        &self,
        tenant_id: TenantId,
        skill_id: SkillId,
    ) -> Result<Vec<SkillFileRow>> {
        let mut tx = self.begin_tenant(tenant_id).await?;
        let rows = sqlx::query_as::<_, SkillFileRow>(
            "SELECT f.path, f.kind, f.mime, f.size_bytes, f.sha256
               FROM skills s
               JOIN skill_files f
                 ON f.tenant_id = s.tenant_id AND f.revision_id = s.current_revision_id
              WHERE s.tenant_id = $1 AND s.id = $2
              ORDER BY f.path",
        )
        .bind(tenant_id.into_inner())
        .bind(skill_id.into_inner())
        .fetch_all(tx.conn())
        .await?;
        tx.commit().await?;
        Ok(rows)
    }

    /// Loads the complete current bundle for runtime materialization.
    pub async fn skill_bundle_files(
        &self,
        tenant_id: TenantId,
        skill_id: SkillId,
    ) -> Result<Vec<(String, Vec<u8>)>> {
        let mut tx = self.begin_tenant(tenant_id).await?;
        let rows = sqlx::query_as::<_, (String, Vec<u8>)>(
            "SELECT f.path, f.content
               FROM skills s
               JOIN skill_files f
                 ON f.tenant_id = s.tenant_id AND f.revision_id = s.current_revision_id
              WHERE s.tenant_id = $1 AND s.id = $2
              ORDER BY f.path",
        )
        .bind(tenant_id.into_inner())
        .bind(skill_id.into_inner())
        .fetch_all(tx.conn())
        .await?;
        tx.commit().await?;
        Ok(rows)
    }

    /// Reads one file from the current revision.
    pub async fn read_skill_file(
        &self,
        tenant_id: TenantId,
        skill_id: SkillId,
        path: &str,
    ) -> Result<SkillFileContent> {
        let path = validate_path(path)?;
        let mut tx = self.begin_tenant(tenant_id).await?;
        let row = sqlx::query_as::<
            _,
            (
                String,
                String,
                String,
                i64,
                String,
                Vec<u8>,
                i32,
                DateTime<Utc>,
            ),
        >(
            "SELECT f.path, f.kind, f.mime, f.size_bytes, f.sha256, f.content,
                    r.revision, r.created_at
               FROM skills s
               JOIN skill_revisions r
                 ON r.tenant_id = s.tenant_id AND r.id = s.current_revision_id
               JOIN skill_files f
                 ON f.tenant_id = r.tenant_id AND f.revision_id = r.id
              WHERE s.tenant_id = $1 AND s.id = $2 AND f.path = $3",
        )
        .bind(tenant_id.into_inner())
        .bind(skill_id.into_inner())
        .bind(path)
        .fetch_optional(tx.conn())
        .await?
        .ok_or_else(|| StoreError::not_found("skill_file", skill_id))?;
        tx.commit().await?;
        Ok(SkillFileContent {
            metadata: SkillFileRow {
                path: row.0,
                kind: row.1,
                mime: row.2,
                size_bytes: row.3,
                sha256: row.4,
            },
            content: row.5,
            revision: row.6,
            created_at: row.7,
        })
    }
}
