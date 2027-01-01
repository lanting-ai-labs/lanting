//! Read-only skill bundle directory and file APIs.

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use base64::Engine as _;
use lanting_auth::Auth;
use lanting_authz::Action;
use lanting_store::SkillId;
use lanting_store::skill_bundles::SkillFileRow;
use serde::{Deserialize, Serialize};

use crate::error::ApiError;
use crate::routes::authorize;
use crate::state::AppState;

fn store(state: &AppState) -> Result<&lanting_store::Store, ApiError> {
    state.store.as_ref().ok_or_else(|| {
        ApiError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "store_unavailable",
            "store unavailable",
        )
    })
}

/// `GET /skills/{id}/files`
pub async fn list(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Path(skill_id): Path<SkillId>,
) -> Result<Json<Vec<SkillFileRow>>, ApiError> {
    authorize(&state, principal, Action::ReadTooling)?;
    let rows = store(&state)?
        .list_skill_files(principal.tenant_id, skill_id)
        .await
        .map_err(ApiError::from)?;
    Ok(Json(rows))
}

#[derive(Debug, Deserialize)]
pub struct FileQuery {
    pub path: String,
}

#[derive(Debug, Serialize)]
pub struct SkillFileView {
    #[serde(flatten)]
    pub metadata: SkillFileRow,
    pub revision: i32,
    pub created_at: chrono::DateTime<chrono::Utc>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub content: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub content_base64: Option<String>,
}

/// `GET /skills/{id}/files/content?path=...`
pub async fn content(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Path(skill_id): Path<SkillId>,
    Query(query): Query<FileQuery>,
) -> Result<Json<SkillFileView>, ApiError> {
    authorize(&state, principal, Action::ReadTooling)?;
    let file = store(&state)?
        .read_skill_file(principal.tenant_id, skill_id, &query.path)
        .await
        .map_err(ApiError::from)?;
    let (content, content_base64) = if file.metadata.kind == "text" {
        (
            Some(String::from_utf8(file.content).map_err(|_| {
                ApiError::bad_request("invalid_skill_file", "text file is not valid UTF-8")
            })?),
            None,
        )
    } else {
        (
            None,
            Some(base64::engine::general_purpose::STANDARD.encode(file.content)),
        )
    };
    Ok(Json(SkillFileView {
        metadata: file.metadata,
        revision: file.revision,
        created_at: file.created_at,
        content,
        content_base64,
    }))
}
