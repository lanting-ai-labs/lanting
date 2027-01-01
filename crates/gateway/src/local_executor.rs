//! Device pairing and the outbound local-executor job channel.

use axum::Json;
use axum::extract::{Path, State};
use axum::http::header::AUTHORIZATION;
use axum::http::{HeaderMap, StatusCode};
use axum::response::IntoResponse;
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use lanting_auth::Auth;
use lanting_computerd::browser::{BrowserRequest, BrowserResponse};
use lanting_computerd::ops::{ExecRequest, ExecResponse, FsContent, FsListing, FsWriteRequest};
use lanting_execution::LocalExecutorResult;
use lanting_store::upgrade::{DeviceAuth, DeviceRow};
use lanting_types::{TenantId, UserId};
use rand::RngCore;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::error::ApiError;
use crate::state::AppState;

#[derive(Debug, Deserialize)]
pub struct RegisterDeviceRequest {
    pub name: String,
    pub platform: String,
    #[serde(default)]
    pub executor_version: String,
    #[serde(default)]
    pub capabilities: serde_json::Value,
}

#[derive(Debug, Serialize)]
pub struct RegisteredDeviceView {
    #[serde(flatten)]
    pub device: DeviceRow,
    /// Returned once. Only its SHA-256 digest is persisted.
    pub token: String,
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

fn hash_token(token: &str) -> String {
    hex::encode(Sha256::digest(token.as_bytes()))
}

fn device_token(tenant_id: TenantId) -> String {
    let mut secret = [0u8; 32];
    rand::rng().fill_bytes(&mut secret);
    format!("ld.{}.{}", tenant_id, URL_SAFE_NO_PAD.encode(secret))
}

fn parse_device_token(headers: &HeaderMap) -> Result<(TenantId, String), ApiError> {
    let raw = headers
        .get(AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.strip_prefix("Bearer "))
        .ok_or_else(|| ApiError::unauthorized("device token required"))?;
    let mut parts = raw.splitn(3, '.');
    if parts.next() != Some("ld") {
        return Err(ApiError::unauthorized("invalid device token"));
    }
    let tenant = parts
        .next()
        .and_then(|value| value.parse::<Uuid>().ok())
        .map(TenantId::new)
        .ok_or_else(|| ApiError::unauthorized("invalid device token"))?;
    if parts.next().is_none_or(|secret| secret.len() < 32) {
        return Err(ApiError::unauthorized("invalid device token"));
    }
    Ok((tenant, hash_token(raw)))
}

async fn device_auth(state: &AppState, headers: &HeaderMap) -> Result<DeviceAuth, ApiError> {
    let (tenant, hash) = parse_device_token(headers)?;
    let auth = store(state)?
        .authenticate_device(tenant, &hash)
        .await
        .map_err(ApiError::from)?
        .ok_or_else(|| ApiError::unauthorized("invalid device token"))?;
    if auth.status != "active" {
        return Err(ApiError::new(
            StatusCode::FORBIDDEN,
            "device_revoked",
            "this device has been revoked",
        ));
    }
    Ok(auth)
}

/// `POST /local-executor/devices` pairs the signed-in user's desktop.
pub async fn register_device(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Json(body): Json<RegisterDeviceRequest>,
) -> Result<(StatusCode, Json<RegisteredDeviceView>), ApiError> {
    let token = device_token(principal.tenant_id);
    let device = store(&state)?
        .register_device(
            principal.tenant_id,
            principal.user_id,
            &body.name,
            &body.platform,
            &body.executor_version,
            body.capabilities,
            &hash_token(&token),
        )
        .await
        .map_err(ApiError::from)?;
    Ok((
        StatusCode::CREATED,
        Json(RegisteredDeviceView { device, token }),
    ))
}

/// `GET /local-executor/devices` lists only the caller's devices.
pub async fn list_devices(
    State(state): State<AppState>,
    Auth(principal): Auth,
) -> Result<Json<Vec<DeviceRow>>, ApiError> {
    let rows = store(&state)?
        .list_devices(principal.tenant_id, principal.user_id)
        .await
        .map_err(ApiError::from)?;
    Ok(Json(rows))
}

#[derive(Debug, Deserialize)]
pub struct RegisterWorkspaceGrantRequest {
    pub id: Uuid,
    pub label: String,
    pub path_hash: String,
    #[serde(default = "default_workspace_access")]
    pub access: String,
}

fn default_workspace_access() -> String {
    "read_write".to_owned()
}

/// `POST /local-executor/grants` registers a device-local directory without
/// sending its absolute path to the control plane.
pub async fn register_workspace_grant(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<RegisterWorkspaceGrantRequest>,
) -> Result<StatusCode, ApiError> {
    let auth = device_auth(&state, &headers).await?;
    store(&state)?
        .register_workspace_grant(&auth, body.id, &body.label, &body.path_hash, &body.access)
        .await
        .map_err(ApiError::from)?;
    Ok(StatusCode::NO_CONTENT)
}

/// `GET /local-executor/jobs/next` long-polls from the desktop side.
pub async fn next_job(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<impl axum::response::IntoResponse, ApiError> {
    let auth = device_auth(&state, &headers).await?;
    let owner = format!("{}:{}", auth.id, Uuid::new_v4());
    let job = store(&state)?
        .lease_local_job(&auth, &owner)
        .await
        .map_err(ApiError::from)?;
    match job {
        Some(job) => {
            let job = lanting_execution::LocalExecutorJob::try_from(job).map_err(ApiError::from)?;
            Ok((StatusCode::OK, Json(job)).into_response())
        }
        None => Ok(StatusCode::NO_CONTENT.into_response()),
    }
}

/// `POST /local-executor/jobs/{id}/result` reports a leased operation.
pub async fn complete_job(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(job_id): Path<Uuid>,
    Json(result): Json<LocalExecutorResult>,
) -> Result<StatusCode, ApiError> {
    let auth = device_auth(&state, &headers).await?;
    store(&state)?
        .complete_local_job(&auth, job_id, &result)
        .await
        .map_err(ApiError::from)?;
    Ok(StatusCode::NO_CONTENT)
}

/// Internal worker-facing exec endpoint. The worker authenticates with the
/// deployment-local executor token and supplies the run's real user, space
/// and permission mode. The operation is queued to that user's desktop; this
/// handler never contacts a container-side computer daemon.
pub async fn proxy_exec(
    State(state): State<AppState>,
    Path((tenant_id, space_id, user_id)): Path<(TenantId, lanting_types::SpaceId, UserId)>,
    headers: HeaderMap,
    Json(request): Json<ExecRequest>,
) -> Result<Json<ExecResponse>, ApiError> {
    let expected = std::env::var("LANTING_LOCAL_EXECUTOR_TOKEN")
        .ok()
        .filter(|value| !value.is_empty())
        .ok_or_else(|| {
            ApiError::new(
                StatusCode::SERVICE_UNAVAILABLE,
                "local_executor_proxy_disabled",
                "local executor proxy is not configured",
            )
        })?;
    let supplied = headers
        .get(AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.strip_prefix("Bearer "))
        .unwrap_or_default();
    if supplied.as_bytes() != expected.as_bytes() {
        return Err(ApiError::unauthorized("invalid local executor token"));
    }
    let mode = headers
        .get("x-lanting-permission-mode")
        .and_then(|value| value.to_str().ok())
        .unwrap_or("request");
    let operation = serde_json::json!({
        "kind": "exec",
        "command": request.command,
        "timeout_ms": request.timeout_ms,
    });
    let result = store(&state)?
        .run_on_local_device(tenant_id, space_id, user_id, mode, operation)
        .await
        .map_err(ApiError::from)?;
    Ok(Json(ExecResponse {
        stdout: result.stdout,
        stderr: result.stderr,
        exit_code: result.exit_code,
        stdout_truncated: false,
        stderr_truncated: false,
    }))
}

fn internal_proxy_mode(headers: &HeaderMap) -> Result<String, ApiError> {
    let expected = std::env::var("LANTING_LOCAL_EXECUTOR_TOKEN")
        .ok()
        .filter(|value| !value.is_empty())
        .ok_or_else(|| {
            ApiError::new(
                StatusCode::SERVICE_UNAVAILABLE,
                "local_executor_proxy_disabled",
                "local executor proxy is not configured",
            )
        })?;
    let supplied = headers
        .get(AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.strip_prefix("Bearer "))
        .unwrap_or_default();
    if supplied.as_bytes() != expected.as_bytes() {
        return Err(ApiError::unauthorized("invalid local executor token"));
    }
    Ok(headers
        .get("x-lanting-permission-mode")
        .and_then(|value| value.to_str().ok())
        .unwrap_or("request")
        .to_owned())
}

/// `GET /local-executor/proxy/{tenant}/{space}/{user}/fs?path=...`
pub async fn proxy_list(
    State(state): State<AppState>,
    Path((tenant_id, space_id, user_id)): Path<(TenantId, lanting_types::SpaceId, UserId)>,
    headers: HeaderMap,
    axum::extract::Query(query): axum::extract::Query<LocalFsQuery>,
) -> Result<Json<FsListing>, ApiError> {
    let mode = internal_proxy_mode(&headers)?;
    let result = store(&state)?
        .run_on_local_device(
            tenant_id,
            space_id,
            user_id,
            &mode,
            serde_json::json!({"kind": "list", "path": query.path}),
        )
        .await
        .map_err(ApiError::from)?;
    if result.exit_code != Some(0) {
        return Err(ApiError::new(
            StatusCode::BAD_GATEWAY,
            "local_filesystem_error",
            result.stderr,
        ));
    }
    serde_json::from_str(&result.stdout)
        .map(Json)
        .map_err(|_| ApiError::internal("local executor returned an invalid listing"))
}

/// `GET /local-executor/files?path=...` lets the signed-in desktop user browse
/// the workspace grant of their most recently active paired device.
pub async fn list_owned_files(
    State(state): State<AppState>,
    Auth(principal): Auth,
    axum::extract::Query(query): axum::extract::Query<LocalFsQuery>,
) -> Result<Json<FsListing>, ApiError> {
    let result = store(&state)?
        .run_on_local_device(
            principal.tenant_id,
            principal.space_id,
            principal.user_id,
            "request",
            serde_json::json!({"kind": "list", "path": query.path}),
        )
        .await
        .map_err(ApiError::from)?;
    if result.exit_code != Some(0) {
        return Err(ApiError::new(
            StatusCode::BAD_GATEWAY,
            "local_filesystem_error",
            result.stderr,
        ));
    }
    serde_json::from_str(&result.stdout)
        .map(Json)
        .map_err(|_| ApiError::internal("local executor returned an invalid listing"))
}

#[derive(Debug, Deserialize)]
pub struct LocalFsQuery {
    #[serde(default)]
    pub path: String,
}

/// `GET /local-executor/proxy/{tenant}/{space}/{user}/fs/read?path=...`
pub async fn proxy_read(
    State(state): State<AppState>,
    Path((tenant_id, space_id, user_id)): Path<(TenantId, lanting_types::SpaceId, UserId)>,
    headers: HeaderMap,
    axum::extract::Query(query): axum::extract::Query<LocalFsQuery>,
) -> Result<Json<FsContent>, ApiError> {
    let mode = internal_proxy_mode(&headers)?;
    let result = store(&state)?
        .run_on_local_device(
            tenant_id,
            space_id,
            user_id,
            &mode,
            serde_json::json!({"kind": "read", "path": query.path}),
        )
        .await
        .map_err(ApiError::from)?;
    if result.exit_code != Some(0) {
        return Err(ApiError::new(
            StatusCode::BAD_GATEWAY,
            "local_filesystem_error",
            result.stderr,
        ));
    }
    serde_json::from_str(&result.stdout)
        .map(Json)
        .map_err(|_| ApiError::internal("local executor returned invalid file content"))
}

/// `GET /local-executor/files/read?path=...` reads a file from the same
/// sandboxed workspace grant.
pub async fn read_owned_file(
    State(state): State<AppState>,
    Auth(principal): Auth,
    axum::extract::Query(query): axum::extract::Query<LocalFsQuery>,
) -> Result<Json<FsContent>, ApiError> {
    let result = store(&state)?
        .run_on_local_device(
            principal.tenant_id,
            principal.space_id,
            principal.user_id,
            "request",
            serde_json::json!({"kind": "read", "path": query.path}),
        )
        .await
        .map_err(ApiError::from)?;
    if result.exit_code != Some(0) {
        return Err(ApiError::new(
            StatusCode::BAD_GATEWAY,
            "local_filesystem_error",
            result.stderr,
        ));
    }
    serde_json::from_str(&result.stdout)
        .map(Json)
        .map_err(|_| ApiError::internal("local executor returned invalid file content"))
}

/// `PUT /local-executor/proxy/{tenant}/{space}/{user}/fs/write`
pub async fn proxy_write(
    State(state): State<AppState>,
    Path((tenant_id, space_id, user_id)): Path<(TenantId, lanting_types::SpaceId, UserId)>,
    headers: HeaderMap,
    Json(request): Json<FsWriteRequest>,
) -> Result<StatusCode, ApiError> {
    let mode = internal_proxy_mode(&headers)?;
    let result = store(&state)?
        .run_on_local_device(
            tenant_id,
            space_id,
            user_id,
            &mode,
            serde_json::json!({
                "kind": "write",
                "path": request.path,
                "content": request.content,
            }),
        )
        .await
        .map_err(ApiError::from)?;
    if result.exit_code != Some(0) {
        return Err(ApiError::new(
            StatusCode::BAD_GATEWAY,
            "local_filesystem_error",
            result.stderr,
        ));
    }
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Debug, Deserialize)]
pub struct LocalWriteBytesRequest {
    pub path: String,
    pub content_base64: String,
}

/// `PUT /local-executor/proxy/{tenant}/{space}/{user}/fs/write-bytes`
pub async fn proxy_write_bytes(
    State(state): State<AppState>,
    Path((tenant_id, space_id, user_id)): Path<(TenantId, lanting_types::SpaceId, UserId)>,
    headers: HeaderMap,
    Json(request): Json<LocalWriteBytesRequest>,
) -> Result<StatusCode, ApiError> {
    let mode = internal_proxy_mode(&headers)?;
    let result = store(&state)?
        .run_on_local_device(
            tenant_id,
            space_id,
            user_id,
            &mode,
            serde_json::json!({
                "kind": "write_bytes",
                "path": request.path,
                "content_base64": request.content_base64,
            }),
        )
        .await
        .map_err(ApiError::from)?;
    if result.exit_code != Some(0) {
        return Err(ApiError::new(
            StatusCode::BAD_GATEWAY,
            "local_filesystem_error",
            result.stderr,
        ));
    }
    Ok(StatusCode::NO_CONTENT)
}

/// `POST /local-executor/proxy/{tenant}/{space}/{user}/browser`
pub async fn proxy_browser(
    State(state): State<AppState>,
    Path((tenant_id, space_id, user_id)): Path<(TenantId, lanting_types::SpaceId, UserId)>,
    headers: HeaderMap,
    Json(request): Json<BrowserRequest>,
) -> Result<Json<BrowserResponse>, ApiError> {
    let mode = internal_proxy_mode(&headers)?;
    let result = store(&state)?
        .run_on_local_device(
            tenant_id,
            space_id,
            user_id,
            &mode,
            serde_json::json!({
                "kind": "browser",
                "request": request,
            }),
        )
        .await
        .map_err(ApiError::from)?;
    if result.exit_code != Some(0) {
        return Err(ApiError::new(
            StatusCode::BAD_GATEWAY,
            "local_browser_error",
            result.stderr,
        ));
    }
    serde_json::from_str(&result.stdout)
        .map(Json)
        .map_err(|_| ApiError::internal("local executor returned an invalid browser response"))
}

#[derive(Debug, Serialize)]
pub struct PlatformStatus {
    pub is_platform_admin: bool,
}

/// `GET /platform/me` tells the client whether to show platform management.
pub async fn platform_status(
    State(state): State<AppState>,
    Auth(principal): Auth,
) -> Result<Json<PlatformStatus>, ApiError> {
    let is_platform_admin = store(&state)?
        .is_platform_admin(principal.user_id)
        .await
        .map_err(ApiError::from)?;
    Ok(Json(PlatformStatus { is_platform_admin }))
}

async fn require_platform(state: &AppState, user_id: UserId) -> Result<(), ApiError> {
    if store(state)?
        .is_platform_admin(user_id)
        .await
        .map_err(ApiError::from)?
    {
        Ok(())
    } else {
        Err(ApiError::new(
            StatusCode::FORBIDDEN,
            "platform_admin_required",
            "platform administrator permission required",
        ))
    }
}

/// `GET /platform/admins`
pub async fn list_platform_admins(
    State(state): State<AppState>,
    Auth(principal): Auth,
) -> Result<Json<Vec<lanting_store::upgrade::PlatformAdminRow>>, ApiError> {
    require_platform(&state, principal.user_id).await?;
    Ok(Json(
        store(&state)?
            .list_platform_admins()
            .await
            .map_err(ApiError::from)?,
    ))
}

#[derive(Debug, Deserialize)]
pub struct PlatformAdminRequest {
    pub user_id: UserId,
}

/// `POST /platform/admins`
pub async fn grant_platform_admin(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Json(body): Json<PlatformAdminRequest>,
) -> Result<(StatusCode, Json<lanting_store::upgrade::PlatformAdminRow>), ApiError> {
    require_platform(&state, principal.user_id).await?;
    let row = store(&state)?
        .grant_platform_admin(principal.user_id, body.user_id)
        .await
        .map_err(ApiError::from)?;
    Ok((StatusCode::CREATED, Json(row)))
}

/// `DELETE /platform/admins/{user_id}`
pub async fn revoke_platform_admin(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Path(user_id): Path<UserId>,
) -> Result<StatusCode, ApiError> {
    require_platform(&state, principal.user_id).await?;
    store(&state)?
        .revoke_platform_admin(principal.user_id, user_id)
        .await
        .map_err(ApiError::from)?;
    Ok(StatusCode::NO_CONTENT)
}

/// `GET /platform/spaces`
pub async fn list_platform_spaces(
    State(state): State<AppState>,
    Auth(principal): Auth,
) -> Result<Json<Vec<lanting_store::upgrade::PlatformSpaceRow>>, ApiError> {
    require_platform(&state, principal.user_id).await?;
    Ok(Json(
        store(&state)?
            .list_platform_spaces()
            .await
            .map_err(ApiError::from)?,
    ))
}

#[derive(Debug, Deserialize)]
pub struct CreatePlatformSpaceRequest {
    pub tenant_id: TenantId,
    pub name: String,
    pub administrator_user_id: UserId,
}

/// `POST /platform/spaces`
pub async fn create_platform_space(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Json(body): Json<CreatePlatformSpaceRequest>,
) -> Result<(StatusCode, Json<lanting_store::upgrade::PlatformSpaceRow>), ApiError> {
    require_platform(&state, principal.user_id).await?;
    let row = store(&state)?
        .create_platform_space(
            principal.user_id,
            body.tenant_id,
            &body.name,
            body.administrator_user_id,
        )
        .await
        .map_err(ApiError::from)?;
    Ok((StatusCode::CREATED, Json(row)))
}

/// `GET /platform/spaces/{tenant_id}/{space_id}/members`
pub async fn list_platform_members(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Path((tenant_id, space_id)): Path<(TenantId, lanting_types::SpaceId)>,
) -> Result<Json<Vec<PlatformMemberView>>, ApiError> {
    require_platform(&state, principal.user_id).await?;
    let rows = store(&state)?
        .list_platform_members(principal.user_id, tenant_id, space_id)
        .await
        .map_err(ApiError::from)?;
    Ok(Json(
        rows.into_iter().map(PlatformMemberView::from).collect(),
    ))
}

#[derive(Debug, Deserialize)]
pub struct PlatformMemberRequest {
    pub user_id: UserId,
    pub role: lanting_authz::Role,
}

/// `PUT /platform/spaces/{tenant_id}/{space_id}/members`
pub async fn set_platform_member_role(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Path((tenant_id, space_id)): Path<(TenantId, lanting_types::SpaceId)>,
    Json(body): Json<PlatformMemberRequest>,
) -> Result<Json<PlatformMemberView>, ApiError> {
    require_platform(&state, principal.user_id).await?;
    let row = store(&state)?
        .set_platform_member_role(
            principal.user_id,
            tenant_id,
            space_id,
            body.user_id,
            body.role,
        )
        .await
        .map_err(ApiError::from)?;
    Ok(Json(PlatformMemberView::from(row)))
}

#[derive(Debug, Serialize)]
pub struct PlatformMemberView {
    pub tenant_id: TenantId,
    pub space_id: lanting_types::SpaceId,
    pub user_id: UserId,
    pub email: String,
    pub display_name: String,
    pub role: String,
    pub created_at: chrono::DateTime<chrono::Utc>,
}

impl From<lanting_store::MembershipRow> for PlatformMemberView {
    fn from(row: lanting_store::MembershipRow) -> Self {
        Self {
            tenant_id: row.tenant_id,
            space_id: row.space_id,
            user_id: row.user_id,
            email: row.email,
            display_name: row.display_name,
            role: row.role.as_db().to_owned(),
            created_at: row.created_at,
        }
    }
}

/// `DELETE /platform/spaces/{tenant_id}/{space_id}/members/{user_id}`
pub async fn remove_platform_member(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Path((tenant_id, space_id, user_id)): Path<(TenantId, lanting_types::SpaceId, UserId)>,
) -> Result<StatusCode, ApiError> {
    require_platform(&state, principal.user_id).await?;
    store(&state)?
        .remove_platform_member(principal.user_id, tenant_id, space_id, user_id)
        .await
        .map_err(ApiError::from)?;
    Ok(StatusCode::NO_CONTENT)
}
