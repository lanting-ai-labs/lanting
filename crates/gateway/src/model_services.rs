//! Unified platform, team and personal model service API.

use axum::Json;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use lanting_auth::Auth;
use lanting_authz::Role;
use lanting_store::model_services::{ModelServiceRow, NewModelService};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

use crate::error::ApiError;
use crate::state::AppState;

#[derive(Debug, Deserialize)]
pub struct ModelServiceRequest {
    pub scope: String,
    pub name: String,
    pub provider: Option<String>,
    pub base_url: Option<String>,
    pub api_key: String,
    #[serde(default)]
    pub models: Vec<Value>,
}

#[derive(Debug, Serialize)]
pub struct ModelServiceView {
    #[serde(flatten)]
    pub service: ModelServiceRow,
    pub can_manage: bool,
}

fn store(state: &AppState) -> Result<&lanting_store::Store, ApiError> {
    state.store.as_ref().ok_or_else(|| {
        ApiError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "store_unavailable",
            "store unavailable",
        )
    })
}

async fn platform_admin(state: &AppState, user: lanting_types::UserId) -> Result<bool, ApiError> {
    store(state)?
        .is_platform_admin(user)
        .await
        .map_err(ApiError::from)
}

fn can_manage(
    principal_role: Role,
    principal_user: lanting_types::UserId,
    row: &ModelServiceRow,
    platform: bool,
) -> bool {
    match row.scope.as_str() {
        "platform" => platform,
        "team" => matches!(principal_role, Role::Admin | Role::Owner),
        "personal" => row.user_id == Some(principal_user.into_inner()),
        _ => false,
    }
}

/// `GET /model-services`
pub async fn list(
    State(state): State<AppState>,
    Auth(principal): Auth,
) -> Result<Json<Vec<ModelServiceView>>, ApiError> {
    let platform = platform_admin(&state, principal.user_id).await?;
    let rows = store(&state)?
        .list_model_services(principal.tenant_id, principal.space_id, principal.user_id)
        .await
        .map_err(ApiError::from)?;
    Ok(Json(
        rows.into_iter()
            .map(|service| ModelServiceView {
                can_manage: can_manage(principal.role, principal.user_id, &service, platform),
                service,
            })
            .collect(),
    ))
}

/// `POST /model-services`
pub async fn create(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Json(body): Json<ModelServiceRequest>,
) -> Result<(StatusCode, Json<ModelServiceView>), ApiError> {
    let platform = platform_admin(&state, principal.user_id).await?;
    let permitted = match body.scope.as_str() {
        "platform" => platform,
        "team" => matches!(principal.role, Role::Admin | Role::Owner),
        "personal" => true,
        _ => {
            return Err(ApiError::bad_request(
                "invalid_model_service_scope",
                "scope must be platform, team or personal",
            ));
        }
    };
    if !permitted {
        return Err(ApiError::new(
            StatusCode::FORBIDDEN,
            "model_service_scope_forbidden",
            "you cannot manage this model service scope",
        ));
    }
    let name = body.name.trim();
    if name.is_empty() || name.chars().count() > 160 {
        return Err(ApiError::bad_request(
            "invalid_model_service",
            "service name must contain 1..160 characters",
        ));
    }
    let api_key = body.api_key.trim();
    if api_key.is_empty() {
        return Err(ApiError::bad_request(
            "invalid_model_service",
            "api_key is required",
        ));
    }
    let cipher = state.model_cipher.as_ref().ok_or_else(|| {
        ApiError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "model_configuration_disabled",
            "model credential encryption is not configured",
        )
    })?;
    let (ciphertext, nonce) = cipher
        .encrypt(api_key.as_bytes())
        .map_err(|_| ApiError::internal("could not encrypt model credential"))?;
    let provider = body
        .provider
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or("openai-compat");
    let service = store(&state)?
        .create_model_service(
            principal.tenant_id,
            principal.space_id,
            principal.user_id,
            principal.user_id,
            NewModelService {
                scope: &body.scope,
                name,
                provider,
                base_url: body.base_url.as_deref().unwrap_or(""),
                models: serde_json::to_value(body.models).map_err(|_| {
                    ApiError::bad_request("invalid_model_service", "invalid models")
                })?,
                ciphertext: &ciphertext,
                nonce: &nonce,
            },
        )
        .await
        .map_err(ApiError::from)?;
    Ok((
        StatusCode::CREATED,
        Json(ModelServiceView {
            service,
            can_manage: true,
        }),
    ))
}

/// `DELETE /model-services/{id}`
pub async fn revoke(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Path(service_id): Path<Uuid>,
) -> Result<StatusCode, ApiError> {
    let platform = platform_admin(&state, principal.user_id).await?;
    let service = store(&state)?
        .list_model_services(principal.tenant_id, principal.space_id, principal.user_id)
        .await
        .map_err(ApiError::from)?
        .into_iter()
        .find(|service| service.id == service_id)
        .ok_or_else(|| ApiError::not_found("model service not found"))?;
    if !can_manage(principal.role, principal.user_id, &service, platform) {
        return Err(ApiError::new(
            StatusCode::FORBIDDEN,
            "model_service_scope_forbidden",
            "you cannot manage this model service",
        ));
    }
    store(&state)?
        .revoke_model_service(
            principal.tenant_id,
            principal.space_id,
            principal.user_id,
            service_id,
        )
        .await
        .map_err(ApiError::from)?;
    Ok(StatusCode::NO_CONTENT)
}
