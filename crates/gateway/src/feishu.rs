//! Feishu bot configuration and normalized message routing.

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::Html;
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use lanting_auth::Auth;
use lanting_authz::Action as AuthAction;
use lanting_store::AgentId;
use lanting_store::connector_bots::FeishuBotRow;
use lanting_store::schedule::ScheduleSpec;
use rand::RngCore;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::error::ApiError;
use crate::routes::{authorize, resolve_run_model, validate_connector_agent};
use crate::state::{AppState, NewTaskInput};

#[derive(Debug, Deserialize)]
pub struct CreateFeishuBotRequest {
    pub name: String,
    pub app_id: String,
    pub app_secret: String,
    pub agent_id: Option<AgentId>,
    pub model: Option<String>,
    #[serde(default = "default_modes")]
    pub allowed_modes: Vec<String>,
}

fn default_modes() -> Vec<String> {
    vec!["request".to_owned(), "approve_for_me".to_owned()]
}

fn validate_modes(modes: &[String]) -> Result<Vec<String>, ApiError> {
    let mut normalized = modes
        .iter()
        .map(|mode| mode.trim().to_ascii_lowercase())
        .collect::<Vec<_>>();
    normalized.sort();
    normalized.dedup();
    if normalized.is_empty()
        || normalized
            .iter()
            .any(|mode| !matches!(mode.as_str(), "request" | "approve_for_me"))
    {
        return Err(ApiError::bad_request(
            "invalid_feishu_permission_modes",
            "Feishu bots only allow request and approve_for_me",
        ));
    }
    Ok(normalized)
}

/// `POST /feishu-bots`
pub async fn create(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Json(body): Json<CreateFeishuBotRequest>,
) -> Result<(StatusCode, Json<FeishuBotRow>), ApiError> {
    authorize(&state, principal, AuthAction::WriteSession)?;
    let name = body.name.trim();
    let app_id = body.app_id.trim();
    let app_secret = body.app_secret.trim();
    if name.is_empty() || app_id.is_empty() || app_secret.is_empty() {
        return Err(ApiError::bad_request(
            "invalid_feishu_bot",
            "name, app_id and app_secret are required",
        ));
    }
    let modes = validate_modes(&body.allowed_modes)?;
    validate_connector_agent(&state, principal, body.agent_id).await?;
    let model = resolve_run_model(&state, principal, body.model.as_deref()).await?;
    let cipher = state.model_cipher.as_ref().ok_or_else(|| {
        ApiError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "connector_secret_encryption_disabled",
            "connector credential encryption is not configured",
        )
    })?;
    let (secret_ciphertext, secret_nonce) = cipher
        .encrypt(app_secret.as_bytes())
        .map_err(|_| ApiError::internal("could not encrypt Feishu app secret"))?;
    let schedule = ScheduleSpec {
        kind: lanting_store::schedule::ScheduleKind::Webhook,
        timezone: "UTC".to_owned(),
        interval_minutes: None,
        run_time: None,
        weekdays: Vec::new(),
        day_of_month: None,
        run_at: None,
    };
    let connector = state
        .backend
        .create_task(
            principal.tenant_id,
            principal.space_id,
            principal.user_id,
            NewTaskInput {
                name: name.to_owned(),
                prompt: "Reply to the Feishu message using this Agent.".to_owned(),
                model,
                project_id: None,
                session_id: None,
                agent_id: body.agent_id,
                schedule_kind: "webhook".to_owned(),
                source_kind: "connector".to_owned(),
                interval_minutes: None,
                timezone: schedule.timezone,
                run_time: None,
                weekdays: Vec::new(),
                day_of_month: None,
                run_at: None,
                enabled: true,
            },
        )
        .await?;
    let store = state.store.as_ref().ok_or_else(|| {
        ApiError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "store_unavailable",
            "store unavailable",
        )
    })?;
    let row = store
        .create_feishu_bot(
            principal.tenant_id,
            principal.space_id,
            connector.id,
            body.agent_id.map(|id| id.into_inner()),
            app_id,
            &secret_ciphertext,
            &secret_nonce,
            &modes,
            principal.user_id,
        )
        .await
        .map_err(ApiError::from)?;
    Ok((StatusCode::CREATED, Json(row)))
}

/// `GET /feishu-bots`
pub async fn list(
    State(state): State<AppState>,
    Auth(principal): Auth,
) -> Result<Json<Vec<FeishuBotRow>>, ApiError> {
    authorize(&state, principal, AuthAction::ReadTooling)?;
    let store = state.store.as_ref().ok_or_else(|| {
        ApiError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "store_unavailable",
            "store unavailable",
        )
    })?;
    Ok(Json(
        store
            .list_feishu_bots(principal.tenant_id, principal.space_id)
            .await
            .map_err(ApiError::from)?,
    ))
}

/// `DELETE /feishu-bots/{id}`
pub async fn delete(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Path(id): Path<Uuid>,
) -> Result<StatusCode, ApiError> {
    authorize(&state, principal, AuthAction::WriteTooling)?;
    let store = state.store.as_ref().ok_or_else(|| {
        ApiError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "store_unavailable",
            "store unavailable",
        )
    })?;
    store
        .delete_feishu_bot(principal.tenant_id, principal.space_id, id)
        .await
        .map_err(ApiError::from)?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Debug, Deserialize)]
pub struct BindFeishuIdentityRequest {
    pub external_user_id: String,
}

/// `POST /feishu-bots/{id}/bind` links the authenticated Lanting member to a
/// Feishu open_id obtained by the bot's OAuth callback.
pub async fn bind_identity(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Path(id): Path<Uuid>,
    Json(body): Json<BindFeishuIdentityRequest>,
) -> Result<StatusCode, ApiError> {
    let external_user_id = body.external_user_id.trim();
    if external_user_id.is_empty() || external_user_id.len() > 160 {
        return Err(ApiError::bad_request(
            "invalid_feishu_identity",
            "external_user_id is required",
        ));
    }
    let store = state.store.as_ref().ok_or_else(|| {
        ApiError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "store_unavailable",
            "store unavailable",
        )
    })?;
    store
        .bind_feishu_identity(
            principal.tenant_id,
            principal.space_id,
            id,
            external_user_id,
            principal.user_id,
        )
        .await
        .map_err(ApiError::from)?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Debug, Serialize)]
pub struct FeishuOAuthStart {
    pub authorization_url: String,
    pub expires_in: i64,
}

/// `POST /feishu-bots/{id}/oauth/start` creates a one-time OAuth URL bound to
/// the authenticated Lanting member and bot.
pub async fn start_oauth(
    State(state): State<AppState>,
    Auth(principal): Auth,
    Path(id): Path<Uuid>,
) -> Result<Json<FeishuOAuthStart>, ApiError> {
    let store = state.store.as_ref().ok_or_else(|| {
        ApiError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "store_unavailable",
            "store unavailable",
        )
    })?;
    let bots = store
        .list_feishu_bots(principal.tenant_id, principal.space_id)
        .await
        .map_err(ApiError::from)?;
    let bot = bots
        .into_iter()
        .find(|bot| bot.id == id && bot.enabled)
        .ok_or_else(|| ApiError::not_found("Feishu bot not found"))?;
    let redirect_uri = std::env::var("LANTING_FEISHU_OAUTH_REDIRECT_URI")
        .ok()
        .map(|value| value.trim().to_owned())
        .filter(|value| value.starts_with("https://"))
        .ok_or_else(|| {
            ApiError::new(
                StatusCode::SERVICE_UNAVAILABLE,
                "feishu_oauth_not_configured",
                "LANTING_FEISHU_OAUTH_REDIRECT_URI is not configured",
            )
        })?;
    let mut random = [0u8; 32];
    rand::rng().fill_bytes(&mut random);
    let state_value = URL_SAFE_NO_PAD.encode(random);
    let state_hash = hex::encode(Sha256::digest(state_value.as_bytes()));
    let expires_in = 600;
    store
        .create_connector_oauth_state(
            &state_hash,
            principal.tenant_id,
            principal.space_id,
            bot.id,
            principal.user_id,
            chrono::Utc::now() + chrono::Duration::seconds(expires_in),
        )
        .await
        .map_err(ApiError::from)?;
    let mut url = reqwest::Url::parse("https://open.feishu.cn/open-apis/authen/v1/authorize")
        .map_err(|_| ApiError::internal("invalid Feishu OAuth URL"))?;
    url.query_pairs_mut()
        .append_pair("app_id", &bot.app_id)
        .append_pair("redirect_uri", &redirect_uri)
        .append_pair("state", &state_value);
    Ok(Json(FeishuOAuthStart {
        authorization_url: url.to_string(),
        expires_in,
    }))
}

#[derive(Debug, Deserialize)]
pub struct FeishuOAuthCallback {
    pub code: String,
    pub state: String,
}

/// `GET /feishu-oauth/callback` consumes the one-time state, exchanges the
/// Feishu code for that bot's `open_id`, and links the member.
pub async fn oauth_callback(
    State(state): State<AppState>,
    Query(query): Query<FeishuOAuthCallback>,
) -> Result<Html<&'static str>, ApiError> {
    let store = state.store.as_ref().ok_or_else(|| {
        ApiError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "store_unavailable",
            "store unavailable",
        )
    })?;
    let state_hash = hex::encode(Sha256::digest(query.state.as_bytes()));
    let pending = store
        .consume_connector_oauth_state(&state_hash)
        .await
        .map_err(ApiError::from)?
        .ok_or_else(|| {
            ApiError::bad_request(
                "invalid_feishu_oauth_state",
                "OAuth state is invalid or expired",
            )
        })?;
    let bots = store
        .list_feishu_runtime_bots(pending.tenant_id)
        .await
        .map_err(ApiError::from)?;
    let bot = bots
        .into_iter()
        .find(|bot| bot.id == pending.bot_id && bot.space_id == pending.space_id)
        .ok_or_else(|| ApiError::not_found("Feishu bot not found"))?;
    let cipher = state.model_cipher.as_ref().ok_or_else(|| {
        ApiError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "feishu_oauth_not_configured",
            "credential encryption is not configured",
        )
    })?;
    let secret = cipher
        .decrypt(&bot.app_secret_ciphertext, &bot.app_secret_nonce)
        .map_err(|_| ApiError::internal("could not decrypt Feishu app secret"))?;
    let secret = String::from_utf8(secret)
        .map_err(|_| ApiError::internal("Feishu app secret is not UTF-8"))?;
    let api_base = std::env::var("LANTING_FEISHU_API_BASE_URL")
        .unwrap_or_else(|_| "https://open.feishu.cn".to_owned());
    let open_id = feishu_open_id(
        &reqwest::Client::new(),
        api_base.trim_end_matches('/'),
        &bot.app_id,
        &secret,
        &query.code,
    )
    .await?;
    store
        .bind_feishu_identity(
            pending.tenant_id,
            pending.space_id,
            pending.bot_id,
            &open_id,
            pending.user_id,
        )
        .await
        .map_err(ApiError::from)?;
    Ok(Html(
        "<!doctype html><meta charset=\"utf-8\"><title>Lanting</title><p>飞书账号绑定成功，可以关闭此页面。</p>",
    ))
}

async fn feishu_open_id(
    client: &reqwest::Client,
    api_base: &str,
    app_id: &str,
    app_secret: &str,
    code: &str,
) -> Result<String, ApiError> {
    let app_token: serde_json::Value = client
        .post(format!(
            "{api_base}/open-apis/auth/v3/app_access_token/internal"
        ))
        .json(&serde_json::json!({
            "app_id": app_id,
            "app_secret": app_secret,
        }))
        .send()
        .await
        .and_then(reqwest::Response::error_for_status)
        .map_err(|_| ApiError::internal("Feishu app token request failed"))?
        .json()
        .await
        .map_err(|_| ApiError::internal("Feishu returned an invalid app token"))?;
    let app_token = app_token
        .get("app_access_token")
        .and_then(serde_json::Value::as_str)
        .ok_or_else(|| ApiError::internal("Feishu omitted app_access_token"))?;
    let user_token: serde_json::Value = client
        .post(format!("{api_base}/open-apis/authen/v1/access_token"))
        .bearer_auth(app_token)
        .json(&serde_json::json!({
            "grant_type": "authorization_code",
            "code": code,
        }))
        .send()
        .await
        .and_then(reqwest::Response::error_for_status)
        .map_err(|_| {
            ApiError::bad_request(
                "feishu_oauth_exchange_failed",
                "Feishu code exchange failed",
            )
        })?
        .json()
        .await
        .map_err(|_| ApiError::internal("Feishu returned an invalid user token"))?;
    let user_token = user_token
        .pointer("/data/access_token")
        .and_then(serde_json::Value::as_str)
        .ok_or_else(|| {
            ApiError::bad_request(
                "feishu_oauth_exchange_failed",
                "Feishu omitted access_token",
            )
        })?;
    let profile: serde_json::Value = client
        .get(format!("{api_base}/open-apis/authen/v1/user_info"))
        .bearer_auth(user_token)
        .send()
        .await
        .and_then(reqwest::Response::error_for_status)
        .map_err(|_| ApiError::internal("Feishu profile request failed"))?
        .json()
        .await
        .map_err(|_| ApiError::internal("Feishu returned an invalid profile"))?;
    profile
        .pointer("/data/open_id")
        .and_then(serde_json::Value::as_str)
        .map(str::to_owned)
        .ok_or_else(|| ApiError::internal("Feishu profile omitted open_id"))
}

/// Normalized subset of Feishu message events handled by the long connection.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FeishuMessage {
    pub message_id: String,
    pub chat_id: String,
    pub thread_id: Option<String>,
    pub sender_id: String,
    pub chat_type: String,
    pub mentions_bot: bool,
    pub text: String,
}

/// Routing decision made before any run is created.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum FeishuRoute {
    Reply {
        text: String,
    },
    Ignore,
    Run {
        session_key: String,
        text: String,
        reply_in_thread: bool,
    },
}

/// Applies the externally observable chat rules independently of the network
/// transport, making mention and identity behavior deterministic in tests.
pub fn route_message(
    message: &FeishuMessage,
    linked_user: Option<lanting_types::UserId>,
    space_member: bool,
) -> FeishuRoute {
    if message.chat_type == "group" && !message.mentions_bot {
        return FeishuRoute::Ignore;
    }
    if linked_user.is_none() {
        return FeishuRoute::Reply {
            text: "请先打开 Lanting 桌面端完成飞书账号绑定，再与我对话。".to_owned(),
        };
    }
    if !space_member {
        return FeishuRoute::Reply {
            text: "当前飞书账号尚未加入这个机器人绑定的空间。".to_owned(),
        };
    }
    let text = message.text.trim();
    if text.is_empty() {
        return FeishuRoute::Reply {
            text: "目前只支持文本和富文本消息，请直接输入问题。".to_owned(),
        };
    }
    let (thread, reply_in_thread) = if message.chat_type == "group" {
        (
            message
                .thread_id
                .clone()
                .unwrap_or_else(|| message.message_id.clone()),
            true,
        )
    } else {
        ("direct".to_owned(), false)
    };
    FeishuRoute::Run {
        session_key: format!("{}:{thread}", message.chat_id),
        text: text.to_owned(),
        reply_in_thread,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wiremock::matchers::{body_json, header, method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    fn message(chat_type: &str, mentions_bot: bool) -> FeishuMessage {
        FeishuMessage {
            message_id: "m1".to_owned(),
            chat_id: "c1".to_owned(),
            thread_id: None,
            sender_id: "u1".to_owned(),
            chat_type: chat_type.to_owned(),
            mentions_bot,
            text: "hello".to_owned(),
        }
    }

    #[test]
    fn group_messages_require_an_explicit_mention() {
        let user = lanting_types::UserId::new(Uuid::new_v4());
        assert_eq!(
            route_message(&message("group", false), Some(user), true),
            FeishuRoute::Ignore
        );
        assert!(matches!(
            route_message(&message("group", true), Some(user), true),
            FeishuRoute::Run { .. }
        ));
    }

    #[test]
    fn unbound_users_never_start_a_run() {
        assert!(matches!(
            route_message(&message("direct", false), None, true),
            FeishuRoute::Reply { .. }
        ));
    }

    #[test]
    fn direct_messages_keep_one_session() {
        let user = lanting_types::UserId::new(Uuid::new_v4());
        let FeishuRoute::Run { session_key, .. } =
            route_message(&message("direct", false), Some(user), true)
        else {
            panic!("expected run");
        };
        assert_eq!(session_key, "c1:direct");
    }

    #[tokio::test]
    async fn oauth_exchange_uses_app_token_then_user_token_and_returns_open_id() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/open-apis/auth/v3/app_access_token/internal"))
            .and(body_json(serde_json::json!({
                "app_id": "cli_test",
                "app_secret": "secret",
            })))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "app_access_token": "app-token",
            })))
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/open-apis/authen/v1/access_token"))
            .and(header("authorization", "Bearer app-token"))
            .and(body_json(serde_json::json!({
                "grant_type": "authorization_code",
                "code": "one-time-code",
            })))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "data": {"access_token": "user-token"},
            })))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/open-apis/authen/v1/user_info"))
            .and(header("authorization", "Bearer user-token"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "data": {"open_id": "ou_member"},
            })))
            .mount(&server)
            .await;

        let open_id = feishu_open_id(
            &reqwest::Client::new(),
            &server.uri(),
            "cli_test",
            "secret",
            "one-time-code",
        )
        .await
        .unwrap();
        assert_eq!(open_id, "ou_member");
    }
}
