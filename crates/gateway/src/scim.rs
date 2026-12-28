//! SCIM 2.0 directory provisioning endpoints.

use std::collections::HashSet;

use axum::Json;
use axum::extract::rejection::JsonRejection;
use axum::extract::{Path, Query, State};
use axum::http::header::{AUTHORIZATION, CONTENT_TYPE, LOCATION, WWW_AUTHENTICATE};
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use lanting_auth::Principal;
use lanting_authz::Role;
use lanting_store::StoreError;
use lanting_types::UserId;
use serde::Deserialize;
use serde_json::{Value, json};
use uuid::Uuid;

use crate::state::{AppState, ScimTokenAuth, ScimUserUpdate, ScimUserView};

const SCIM_CONTENT_TYPE: &str = "application/scim+json";
const USER_SCHEMA: &str = "urn:ietf:params:scim:schemas:core:2.0:User";
const GROUP_SCHEMA: &str = "urn:ietf:params:scim:schemas:core:2.0:Group";
const LIST_SCHEMA: &str = "urn:ietf:params:scim:api:messages:2.0:ListResponse";
const ERROR_SCHEMA: &str = "urn:ietf:params:scim:api:messages:2.0:Error";
const SERVICE_PROVIDER_SCHEMA: &str = "urn:ietf:params:scim:schemas:core:2.0:ServiceProviderConfig";
const RESOURCE_TYPE_SCHEMA: &str = "urn:ietf:params:scim:schemas:core:2.0:ResourceType";
const SCHEMA_SCHEMA: &str = "urn:ietf:params:scim:schemas:core:2.0:Schema";

/// A SCIM protocol error.
#[derive(Debug)]
pub struct ScimError {
    status: StatusCode,
    detail: String,
    scim_type: Option<&'static str>,
}

impl ScimError {
    fn new(status: StatusCode, detail: impl Into<String>) -> Self {
        Self {
            status,
            detail: detail.into(),
            scim_type: None,
        }
    }

    fn typed(status: StatusCode, scim_type: &'static str, detail: impl Into<String>) -> Self {
        Self {
            status,
            detail: detail.into(),
            scim_type: Some(scim_type),
        }
    }

    fn invalid_value(detail: impl Into<String>) -> Self {
        Self::typed(StatusCode::BAD_REQUEST, "invalidValue", detail)
    }

    fn invalid_syntax(detail: impl Into<String>) -> Self {
        Self::typed(StatusCode::BAD_REQUEST, "invalidSyntax", detail)
    }

    fn invalid_filter(detail: impl Into<String>) -> Self {
        Self::typed(StatusCode::BAD_REQUEST, "invalidFilter", detail)
    }

    fn invalid_path(detail: impl Into<String>) -> Self {
        Self::typed(StatusCode::BAD_REQUEST, "invalidPath", detail)
    }

    fn mutability(detail: impl Into<String>) -> Self {
        Self::typed(StatusCode::BAD_REQUEST, "mutability", detail)
    }

    fn unauthorized(detail: impl Into<String>) -> Self {
        Self::new(StatusCode::UNAUTHORIZED, detail)
    }

    fn forbidden(detail: impl Into<String>) -> Self {
        Self::new(StatusCode::FORBIDDEN, detail)
    }
}

impl From<StoreError> for ScimError {
    fn from(error: StoreError) -> Self {
        if error.is_not_found() {
            return Self::new(StatusCode::NOT_FOUND, "SCIM resource not found");
        }
        if error.is_conflict() {
            return Self::new(StatusCode::CONFLICT, error.to_string());
        }
        tracing::error!(error = %error, "storage failure while serving SCIM");
        Self::new(StatusCode::INTERNAL_SERVER_ERROR, "storage failure")
    }
}

impl IntoResponse for ScimError {
    fn into_response(self) -> Response {
        let status = self.status.as_u16();
        let mut body = json!({
            "schemas": [ERROR_SCHEMA],
            "status": status.to_string(),
            "detail": self.detail,
        });
        if let Some(scim_type) = self.scim_type {
            body["scimType"] = Value::String(scim_type.to_owned());
        }
        let mut response = json_response(self.status, body, None);
        if self.status == StatusCode::UNAUTHORIZED {
            response.headers_mut().insert(
                WWW_AUTHENTICATE,
                HeaderValue::from_static("Bearer realm=\"scim\", error=\"invalid_token\""),
            );
        }
        response
    }
}

fn json_response(status: StatusCode, body: Value, location: Option<&str>) -> Response {
    let mut response = Json(body).into_response();
    *response.status_mut() = status;
    response
        .headers_mut()
        .insert(CONTENT_TYPE, HeaderValue::from_static(SCIM_CONTENT_TYPE));
    if let Some(location) = location
        && let Ok(value) = HeaderValue::from_str(location)
    {
        response.headers_mut().insert(LOCATION, value);
    }
    response
}

fn bearer_token(headers: &HeaderMap) -> Option<&str> {
    headers
        .get(AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| {
            value
                .strip_prefix("Bearer ")
                .or_else(|| value.strip_prefix("bearer "))
        })
        .map(str::trim)
        .filter(|value| !value.is_empty())
}

async fn authenticate(state: &AppState, headers: &HeaderMap) -> Result<Principal, ScimError> {
    let token = bearer_token(headers)
        .ok_or_else(|| ScimError::unauthorized("a SCIM bearer token is required"))?;
    match state.backend.authenticate_scim_token(token).await? {
        Some(ScimTokenAuth::Authorized(principal)) => Ok(principal),
        Some(ScimTokenAuth::InsufficientScope) => Err(ScimError::forbidden(
            "the bearer token does not carry the scim scope",
        )),
        Some(ScimTokenAuth::Forbidden) => Err(ScimError::forbidden(
            "SCIM requires an owner or admin token",
        )),
        None => Err(ScimError::unauthorized("invalid SCIM bearer token")),
    }
}

/// `GET /scim/v2/ServiceProviderConfig`.
pub async fn service_provider_config(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Response, ScimError> {
    authenticate(&state, &headers).await?;
    Ok(json_response(
        StatusCode::OK,
        json!({
            "schemas": [SERVICE_PROVIDER_SCHEMA],
            "patch": {"supported": true},
            "bulk": {"supported": false, "maxOperations": 0, "maxPayloadSize": 0},
            "filter": {"supported": true, "maxResults": 200},
            "changePassword": {"supported": false},
            "sort": {"supported": false},
            "etag": {"supported": false},
            "authenticationSchemes": [{
                "type": "oauthbearer",
                "name": "OAuth Bearer Token",
                "description": "Space-scoped PAT with the scim scope",
                "primary": true
            }],
            "meta": {
                "resourceType": "ServiceProviderConfig",
                "location": "/scim/v2/ServiceProviderConfig"
            }
        }),
        None,
    ))
}

/// `GET /scim/v2/ResourceTypes`.
pub async fn resource_types(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Response, ScimError> {
    authenticate(&state, &headers).await?;
    Ok(json_response(
        StatusCode::OK,
        json!({
            "schemas": [LIST_SCHEMA],
            "totalResults": 2,
            "startIndex": 1,
            "itemsPerPage": 2,
            "Resources": [
                {
                    "schemas": [RESOURCE_TYPE_SCHEMA],
                    "id": "User",
                    "name": "User",
                    "endpoint": "/Users",
                    "schema": USER_SCHEMA,
                    "meta": {"resourceType": "ResourceType"}
                },
                {
                    "schemas": [RESOURCE_TYPE_SCHEMA],
                    "id": "Group",
                    "name": "Group",
                    "endpoint": "/Groups",
                    "schema": GROUP_SCHEMA,
                    "meta": {"resourceType": "ResourceType"}
                }
            ]
        }),
        None,
    ))
}

/// `GET /scim/v2/Schemas`.
pub async fn schemas(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Response, ScimError> {
    authenticate(&state, &headers).await?;
    Ok(json_response(
        StatusCode::OK,
        json!({
            "schemas": [LIST_SCHEMA],
            "totalResults": 2,
            "startIndex": 1,
            "itemsPerPage": 2,
            "Resources": [
                {
                    "schemas": [SCHEMA_SCHEMA],
                    "id": USER_SCHEMA,
                    "name": "User",
                    "description": "Core SCIM user attributes supported by Lanting",
                    "attributes": [
                        {"name": "userName", "type": "string", "required": true, "uniqueness": "server"},
                        {"name": "displayName", "type": "string", "required": false},
                        {"name": "externalId", "type": "string", "required": false},
                        {"name": "active", "type": "boolean", "required": false}
                    ],
                    "meta": {"resourceType": "Schema"}
                },
                {
                    "schemas": [SCHEMA_SCHEMA],
                    "id": GROUP_SCHEMA,
                    "name": "Group",
                    "description": "Workspace role groups",
                    "attributes": [
                        {"name": "displayName", "type": "string", "required": true},
                        {"name": "members", "type": "complex", "multiValued": true, "required": false}
                    ],
                    "meta": {"resourceType": "Schema"}
                }
            ]
        }),
        None,
    ))
}

/// Query parameters shared by SCIM collection endpoints.
#[derive(Debug, Default, Deserialize)]
pub struct ScimListQuery {
    #[serde(rename = "startIndex", default)]
    start_index: Option<i64>,
    #[serde(default)]
    count: Option<i64>,
    #[serde(default)]
    filter: Option<String>,
}

#[derive(Debug)]
enum UserFilter {
    UserName(String),
    ExternalId(String),
    Active(bool),
    Id(UserId),
}

fn parse_filter_expression(raw: &str) -> Result<(&str, &str), ScimError> {
    let raw = raw.trim();
    let (attribute, rest) = raw
        .split_once(char::is_whitespace)
        .ok_or_else(|| ScimError::invalid_filter("filter must be `<attribute> eq <value>`"))?;
    let rest = rest.trim();
    let (operator, value) = rest
        .split_once(char::is_whitespace)
        .ok_or_else(|| ScimError::invalid_filter("filter must be `<attribute> eq <value>`"))?;
    if !operator.eq_ignore_ascii_case("eq") {
        return Err(ScimError::invalid_filter(
            "only the `eq` filter operator is supported",
        ));
    }
    let value = value.trim();
    if value.is_empty() {
        return Err(ScimError::invalid_filter("filter value is empty"));
    }
    Ok((attribute, value))
}

fn parse_quoted_value(value: &str) -> Result<String, ScimError> {
    if value.starts_with('"') {
        serde_json::from_str::<String>(value)
            .map_err(|_| ScimError::invalid_filter("filter contains an invalid string"))
    } else {
        Ok(value.to_owned())
    }
}

fn parse_user_filter(raw: &str) -> Result<UserFilter, ScimError> {
    let (attribute, value) = parse_filter_expression(raw)?;
    if attribute.eq_ignore_ascii_case("userName") {
        let value = parse_quoted_value(value)?;
        return Ok(UserFilter::UserName(value.to_ascii_lowercase()));
    }
    if attribute.eq_ignore_ascii_case("externalId") {
        return Ok(UserFilter::ExternalId(parse_quoted_value(value)?));
    }
    if attribute.eq_ignore_ascii_case("active") {
        let value = parse_quoted_value(value)?;
        return value
            .parse::<bool>()
            .map(UserFilter::Active)
            .map_err(|_| ScimError::invalid_filter("active filter must be true or false"));
    }
    if attribute.eq_ignore_ascii_case("id") {
        let value = parse_quoted_value(value)?;
        let id = Uuid::parse_str(&value)
            .map_err(|_| ScimError::invalid_filter("id filter must be a UUID"))?;
        return Ok(UserFilter::Id(UserId::new(id)));
    }
    Err(ScimError::invalid_filter(format!(
        "unsupported filter attribute `{attribute}`"
    )))
}

fn paginate<T>(
    items: Vec<T>,
    query: &ScimListQuery,
) -> Result<(usize, usize, usize, Vec<T>), ScimError> {
    let total = items.len();
    let start_index = query.start_index.unwrap_or(1);
    if start_index < 1 {
        return Err(ScimError::invalid_value("startIndex must be at least 1"));
    }
    let count = query.count.unwrap_or(100);
    if count < 0 {
        return Err(ScimError::invalid_value("count must not be negative"));
    }
    let count = usize::try_from(count.min(200)).unwrap_or(0);
    let start = usize::try_from(start_index - 1).unwrap_or(usize::MAX);
    let page = items.into_iter().skip(start).take(count).collect();
    Ok((total, start_index as usize, count, page))
}

fn user_resource(user: ScimUserView) -> Value {
    let mut resource = json!({
        "schemas": [USER_SCHEMA],
        "id": user.user_id.to_string(),
        "userName": user.user_name.clone(),
        "displayName": user.display_name.clone(),
        "active": user.active,
        "name": {"formatted": user.display_name.clone()},
        "emails": [{
            "value": user.user_name,
            "type": "work",
            "primary": true
        }],
        "roles": [{
            "value": user.role.as_db(),
            "primary": true
        }],
        "meta": {
            "resourceType": "User",
            "created": user.created_at,
            "lastModified": user.updated_at,
            "location": format!("/scim/v2/Users/{}", user.user_id)
        }
    });
    if let Some(external_id) = user.external_id {
        resource["externalId"] = Value::String(external_id);
    }
    resource
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ScimName {
    #[serde(default)]
    formatted: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
struct ScimEmail {
    #[serde(default)]
    value: Option<String>,
    #[serde(default)]
    primary: Option<bool>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScimUserInput {
    #[serde(default)]
    external_id: Option<String>,
    #[serde(default)]
    user_name: Option<String>,
    #[serde(default)]
    display_name: Option<String>,
    #[serde(default)]
    name: Option<ScimName>,
    #[serde(default)]
    active: Option<bool>,
    #[serde(default)]
    emails: Vec<ScimEmail>,
}

fn normalize_email(raw: &str) -> Result<String, ScimError> {
    let email = raw.trim().to_ascii_lowercase();
    if email.is_empty()
        || email.len() > 320
        || email.chars().any(char::is_whitespace)
        || email.matches('@').count() != 1
    {
        return Err(ScimError::invalid_value(
            "userName must be a valid email address",
        ));
    }
    let (local, domain) = email.split_once('@').expect("one @ was checked");
    if local.is_empty() || domain.is_empty() {
        return Err(ScimError::invalid_value(
            "userName must be a valid email address",
        ));
    }
    Ok(email)
}

fn normalize_external_id(raw: Option<&str>) -> Result<Option<String>, ScimError> {
    let Some(raw) = raw else {
        return Ok(None);
    };
    let value = raw.trim();
    if value.is_empty() {
        return Ok(None);
    }
    if value.len() > 255 {
        return Err(ScimError::invalid_value(
            "externalId must be at most 255 characters",
        ));
    }
    Ok(Some(value.to_owned()))
}

fn input_user_name(input: &ScimUserInput) -> Result<String, ScimError> {
    let raw = input
        .user_name
        .as_deref()
        .or_else(|| {
            input
                .emails
                .iter()
                .find(|email| email.primary == Some(true))
                .and_then(|email| email.value.as_deref())
        })
        .or_else(|| {
            input
                .emails
                .first()
                .and_then(|email| email.value.as_deref())
        })
        .ok_or_else(|| ScimError::invalid_value("userName is required"))?;
    normalize_email(raw)
}

fn input_display_name(input: &ScimUserInput, user_name: &str) -> Result<String, ScimError> {
    let raw = input
        .display_name
        .as_deref()
        .or_else(|| {
            input
                .name
                .as_ref()
                .and_then(|name| name.formatted.as_deref())
        })
        .unwrap_or(user_name)
        .trim();
    let display_name = if raw.is_empty() { user_name } else { raw };
    if display_name.len() > 200 {
        return Err(ScimError::invalid_value(
            "displayName must be at most 200 characters",
        ));
    }
    Ok(display_name.to_owned())
}

/// `GET /scim/v2/Users`.
pub async fn list_users(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<ScimListQuery>,
) -> Result<Response, ScimError> {
    let principal = authenticate(&state, &headers).await?;
    let users = state
        .backend
        .list_scim_users(principal.tenant_id, principal.space_id)
        .await?;
    let filter = query.filter.as_deref().map(parse_user_filter).transpose()?;
    let users = users
        .into_iter()
        .filter(|user| match &filter {
            None => true,
            Some(UserFilter::UserName(value)) => user.user_name.eq_ignore_ascii_case(value),
            Some(UserFilter::ExternalId(value)) => {
                user.external_id.as_deref() == Some(value.as_str())
            }
            Some(UserFilter::Active(value)) => user.active == *value,
            Some(UserFilter::Id(value)) => user.user_id == *value,
        })
        .collect();
    let (total, start_index, _, page) = paginate(users, &query)?;
    let resources: Vec<Value> = page.into_iter().map(user_resource).collect();
    Ok(json_response(
        StatusCode::OK,
        json!({
            "schemas": [LIST_SCHEMA],
            "totalResults": total,
            "startIndex": start_index,
            "itemsPerPage": resources.len(),
            "Resources": resources
        }),
        None,
    ))
}

/// `GET /scim/v2/Users/{id}`.
pub async fn get_user(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Response, ScimError> {
    let principal = authenticate(&state, &headers).await?;
    let user_id = Uuid::parse_str(&id)
        .map(UserId::new)
        .map_err(|_| ScimError::new(StatusCode::NOT_FOUND, "SCIM user not found"))?;
    let user = state
        .backend
        .get_scim_user(principal.tenant_id, principal.space_id, user_id)
        .await?;
    Ok(json_response(StatusCode::OK, user_resource(user), None))
}

async fn ensure_can_manage_user(
    state: &AppState,
    principal: Principal,
    user_id: UserId,
) -> Result<ScimUserView, ScimError> {
    let user = state
        .backend
        .get_scim_user(principal.tenant_id, principal.space_id, user_id)
        .await?;
    if principal.role != Role::Owner && user.role == Role::Owner {
        return Err(ScimError::forbidden(
            "only an owner may modify or deactivate another owner",
        ));
    }
    Ok(user)
}

/// `POST /scim/v2/Users`.
pub async fn create_user(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Result<Json<ScimUserInput>, JsonRejection>,
) -> Result<Response, ScimError> {
    let principal = authenticate(&state, &headers).await?;
    let Json(input) = body.map_err(|error| ScimError::invalid_syntax(error.body_text()))?;
    let user_name = input_user_name(&input)?;
    let display_name = input_display_name(&input, &user_name)?;
    let external_id = normalize_external_id(input.external_id.as_deref())?;
    let user = state
        .backend
        .create_scim_user(
            principal.tenant_id,
            principal.space_id,
            external_id.as_deref(),
            &user_name,
            &display_name,
            input.active.unwrap_or(true),
        )
        .await?;
    let _ = state
        .backend
        .record_audit(
            principal.tenant_id,
            principal.space_id,
            principal.user_id,
            "scim.user.create",
        )
        .await;
    let location = format!("/scim/v2/Users/{}", user.user_id);
    Ok(json_response(
        StatusCode::CREATED,
        user_resource(user),
        Some(&location),
    ))
}

/// `PUT /scim/v2/Users/{id}`.
pub async fn replace_user(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    body: Result<Json<ScimUserInput>, JsonRejection>,
) -> Result<Response, ScimError> {
    let principal = authenticate(&state, &headers).await?;
    let user_id = Uuid::parse_str(&id)
        .map(UserId::new)
        .map_err(|_| ScimError::new(StatusCode::NOT_FOUND, "SCIM user not found"))?;
    let Json(input) = body.map_err(|error| ScimError::invalid_syntax(error.body_text()))?;
    let user_name = input_user_name(&input)?;
    let display_name = input_display_name(&input, &user_name)?;
    let external_id = normalize_external_id(input.external_id.as_deref())?;
    ensure_can_manage_user(&state, principal, user_id).await?;
    let user = state
        .backend
        .update_scim_user(
            principal.tenant_id,
            principal.space_id,
            user_id,
            ScimUserUpdate {
                external_id: Some(external_id),
                user_name: Some(user_name),
                display_name: Some(display_name),
                active: Some(input.active.unwrap_or(true)),
            },
        )
        .await?;
    let _ = state
        .backend
        .record_audit(
            principal.tenant_id,
            principal.space_id,
            principal.user_id,
            "scim.user.update",
        )
        .await;
    Ok(json_response(StatusCode::OK, user_resource(user), None))
}

#[derive(Debug, Deserialize)]
pub struct ScimPatchRequest {
    #[serde(rename = "Operations", alias = "operations", default)]
    operations: Vec<ScimPatchOperation>,
}

#[derive(Debug, Deserialize)]
struct ScimPatchOperation {
    #[serde(default)]
    op: String,
    #[serde(default)]
    path: Option<String>,
    #[serde(default)]
    value: Option<Value>,
}

fn normalized_path(path: &str) -> String {
    let lower = path.trim().to_ascii_lowercase();
    let prefix = format!("{}:", USER_SCHEMA.to_ascii_lowercase());
    lower.strip_prefix(&prefix).unwrap_or(&lower).to_owned()
}

fn apply_user_value(
    update: &mut ScimUserUpdate,
    attribute: &str,
    operation: &str,
    value: Option<&Value>,
) -> Result<bool, ScimError> {
    let attribute = attribute.trim().to_ascii_lowercase();
    let remove = operation == "remove";
    match attribute.as_str() {
        "active" => {
            if remove {
                return Err(ScimError::invalid_path("active cannot be removed"));
            }
            let active = value
                .and_then(Value::as_bool)
                .ok_or_else(|| ScimError::invalid_value("active must be a boolean"))?;
            update.active = Some(active);
        }
        "displayname" | "name.formatted" => {
            if remove {
                return Err(ScimError::invalid_path("displayName cannot be removed"));
            }
            let display_name = value
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .ok_or_else(|| ScimError::invalid_value("displayName must be a string"))?;
            if display_name.len() > 200 {
                return Err(ScimError::invalid_value(
                    "displayName must be at most 200 characters",
                ));
            }
            update.display_name = Some(display_name.to_owned());
        }
        "externalid" => {
            if remove || value.is_some_and(Value::is_null) {
                update.external_id = Some(None);
            } else {
                let external_id = value
                    .and_then(Value::as_str)
                    .ok_or_else(|| ScimError::invalid_value("externalId must be a string"))?;
                update.external_id = Some(normalize_external_id(Some(external_id))?);
            }
        }
        "username" => {
            if remove {
                return Err(ScimError::invalid_path("userName cannot be removed"));
            }
            let user_name = value
                .and_then(Value::as_str)
                .ok_or_else(|| ScimError::invalid_value("userName must be a string"))?;
            update.user_name = Some(normalize_email(user_name)?);
        }
        "name" => {
            let object = value
                .and_then(Value::as_object)
                .ok_or_else(|| ScimError::invalid_value("name must be an object"))?;
            let formatted = object
                .get("formatted")
                .ok_or_else(|| ScimError::invalid_value("name.formatted is required"))?;
            return apply_user_value(update, "name.formatted", operation, Some(formatted));
        }
        _ => {
            return Err(ScimError::invalid_path(format!(
                "unsupported path `{attribute}`"
            )));
        }
    }
    Ok(true)
}

fn apply_user_object(
    update: &mut ScimUserUpdate,
    operation: &str,
    value: &Value,
) -> Result<bool, ScimError> {
    let object = value
        .as_object()
        .ok_or_else(|| ScimError::invalid_value("operation value must be an object"))?;
    let mut changed = false;
    for (attribute, value) in object {
        if attribute == "schemas" {
            continue;
        }
        changed |= apply_user_value(update, attribute, operation, Some(value))?;
    }
    Ok(changed)
}

fn user_patch_update(request: &ScimPatchRequest) -> Result<ScimUserUpdate, ScimError> {
    if request.operations.is_empty() {
        return Err(ScimError::invalid_value("Operations must not be empty"));
    }
    let mut update = ScimUserUpdate::default();
    let mut changed = false;
    for operation in &request.operations {
        let op = operation.op.trim().to_ascii_lowercase();
        if !matches!(op.as_str(), "add" | "replace" | "remove") {
            return Err(ScimError::invalid_value(format!(
                "unsupported patch operation `{}`",
                operation.op
            )));
        }
        if let Some(path) = operation.path.as_deref() {
            let path = normalized_path(path);
            changed |= apply_user_value(&mut update, &path, &op, operation.value.as_ref())?;
        } else {
            if op == "remove" {
                return Err(ScimError::invalid_path("remove operations require a path"));
            }
            let value = operation
                .value
                .as_ref()
                .ok_or_else(|| ScimError::invalid_value("patch operation value is required"))?;
            changed |= apply_user_object(&mut update, &op, value)?;
        }
    }
    if !changed {
        return Err(ScimError::invalid_value(
            "patch did not contain supported changes",
        ));
    }
    Ok(update)
}

/// `PATCH /scim/v2/Users/{id}`.
pub async fn patch_user(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    body: Result<Json<ScimPatchRequest>, JsonRejection>,
) -> Result<Response, ScimError> {
    let principal = authenticate(&state, &headers).await?;
    let user_id = Uuid::parse_str(&id)
        .map(UserId::new)
        .map_err(|_| ScimError::new(StatusCode::NOT_FOUND, "SCIM user not found"))?;
    let Json(request) = body.map_err(|error| ScimError::invalid_syntax(error.body_text()))?;
    let update = user_patch_update(&request)?;
    ensure_can_manage_user(&state, principal, user_id).await?;
    let user = state
        .backend
        .update_scim_user(principal.tenant_id, principal.space_id, user_id, update)
        .await?;
    let _ = state
        .backend
        .record_audit(
            principal.tenant_id,
            principal.space_id,
            principal.user_id,
            "scim.user.update",
        )
        .await;
    Ok(json_response(StatusCode::OK, user_resource(user), None))
}

/// `DELETE /scim/v2/Users/{id}` — deactivates the user while retaining SCIM state.
pub async fn delete_user(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Response, ScimError> {
    let principal = authenticate(&state, &headers).await?;
    let user_id = Uuid::parse_str(&id)
        .map(UserId::new)
        .map_err(|_| ScimError::new(StatusCode::NOT_FOUND, "SCIM user not found"))?;
    ensure_can_manage_user(&state, principal, user_id).await?;
    state
        .backend
        .update_scim_user(
            principal.tenant_id,
            principal.space_id,
            user_id,
            ScimUserUpdate {
                active: Some(false),
                ..ScimUserUpdate::default()
            },
        )
        .await?;
    let _ = state
        .backend
        .record_audit(
            principal.tenant_id,
            principal.space_id,
            principal.user_id,
            "scim.user.deactivate",
        )
        .await;
    Ok(StatusCode::NO_CONTENT.into_response())
}

fn role_group_id(role: Role) -> &'static str {
    role.as_db()
}

fn role_group_name(role: Role) -> &'static str {
    match role {
        Role::Owner => "Owner",
        Role::Admin => "Admin",
        Role::Member => "Member",
        Role::Viewer => "Viewer",
    }
}

fn parse_group_id(id: &str) -> Result<Role, ScimError> {
    Role::from_db(&id.to_ascii_lowercase())
        .ok_or_else(|| ScimError::new(StatusCode::NOT_FOUND, "SCIM group not found"))
}

fn group_resource(role: Role, members: &[crate::state::MemberView]) -> Value {
    let resources: Vec<Value> = members
        .iter()
        .filter(|member| member.role == role)
        .map(|member| {
            json!({
                "value": member.user_id.to_string(),
                "display": member.display_name
            })
        })
        .collect();
    json!({
        "schemas": [GROUP_SCHEMA],
        "id": role_group_id(role),
        "displayName": role_group_name(role),
        "members": resources,
        "meta": {
            "resourceType": "Group",
            "location": format!("/scim/v2/Groups/{}", role_group_id(role))
        }
    })
}

/// `GET /scim/v2/Groups` — fixed workspace role groups.
pub async fn list_groups(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<ScimListQuery>,
) -> Result<Response, ScimError> {
    let principal = authenticate(&state, &headers).await?;
    let members = state
        .backend
        .list_members(principal.tenant_id, principal.space_id)
        .await?;
    let filter = query
        .filter
        .as_deref()
        .map(parse_group_filter)
        .transpose()?;
    let roles: Vec<Role> = Role::ALL
        .into_iter()
        .filter(|role| {
            filter
                .as_ref()
                .is_none_or(|name| role_group_name(*role).eq_ignore_ascii_case(name))
        })
        .collect();
    let (total, start_index, _, page) = paginate(roles, &query)?;
    let resources: Vec<Value> = page
        .into_iter()
        .map(|role| group_resource(role, &members))
        .collect();
    Ok(json_response(
        StatusCode::OK,
        json!({
            "schemas": [LIST_SCHEMA],
            "totalResults": total,
            "startIndex": start_index,
            "itemsPerPage": resources.len(),
            "Resources": resources
        }),
        None,
    ))
}

fn parse_group_filter(raw: &str) -> Result<String, ScimError> {
    let (attribute, value) = parse_filter_expression(raw)?;
    if !attribute.eq_ignore_ascii_case("displayName") {
        return Err(ScimError::invalid_filter(format!(
            "unsupported group filter attribute `{attribute}`"
        )));
    }
    parse_quoted_value(value)
}

async fn group_response(
    state: &AppState,
    principal: Principal,
    role: Role,
) -> Result<Value, ScimError> {
    let members = state
        .backend
        .list_members(principal.tenant_id, principal.space_id)
        .await?;
    Ok(group_resource(role, &members))
}

/// `GET /scim/v2/Groups/{id}`.
pub async fn get_group(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Response, ScimError> {
    let principal = authenticate(&state, &headers).await?;
    let role = parse_group_id(&id)?;
    Ok(json_response(
        StatusCode::OK,
        group_response(&state, principal, role).await?,
        None,
    ))
}

#[derive(Debug, Deserialize)]
struct ScimMemberInput {
    value: String,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScimGroupInput {
    #[serde(default)]
    display_name: Option<String>,
    #[serde(default)]
    members: Vec<ScimMemberInput>,
}

fn parse_member_ids(value: Option<&Value>) -> Result<Vec<UserId>, ScimError> {
    let value = value.ok_or_else(|| ScimError::invalid_value("members value is required"))?;
    let entries: Vec<&Value> = match value {
        Value::Array(entries) => entries.iter().collect(),
        Value::Object(_) => vec![value],
        _ => {
            return Err(ScimError::invalid_value(
                "members must be an object or array",
            ));
        }
    };
    entries
        .into_iter()
        .map(|entry| {
            let raw = entry
                .as_str()
                .or_else(|| entry.get("value").and_then(Value::as_str))
                .ok_or_else(|| ScimError::invalid_value("group member value is required"))?;
            Uuid::parse_str(raw)
                .map(UserId::new)
                .map_err(|_| ScimError::invalid_value("group member value must be a UUID"))
        })
        .collect()
}

fn parse_member_path_id(path: &str) -> Result<Option<UserId>, ScimError> {
    let lower = path.trim().to_ascii_lowercase();
    let Some(rest) = lower.strip_prefix("members[value eq ") else {
        return Ok(None);
    };
    let raw = rest
        .strip_suffix(']')
        .ok_or_else(|| ScimError::invalid_path("invalid members filter path"))?
        .trim();
    let raw = raw
        .strip_prefix('"')
        .and_then(|value| value.strip_suffix('"'))
        .ok_or_else(|| ScimError::invalid_path("member value must be quoted"))?;
    Uuid::parse_str(raw)
        .map(UserId::new)
        .map(Some)
        .map_err(|_| ScimError::invalid_path("member value must be a UUID"))
}

fn validate_role_change(
    principal: Principal,
    current: Role,
    target: Role,
) -> Result<(), ScimError> {
    if principal.role != Role::Owner && (current == Role::Owner || target == Role::Owner) {
        return Err(ScimError::forbidden(
            "only an owner may grant, change, or remove an owner role",
        ));
    }
    Ok(())
}

async fn set_members_role(
    state: &AppState,
    principal: Principal,
    role: Role,
    members: &[crate::state::MemberView],
    user_ids: &[UserId],
) -> Result<(), ScimError> {
    for user_id in user_ids {
        let member = members
            .iter()
            .find(|member| member.user_id == *user_id)
            .ok_or_else(|| {
                ScimError::invalid_value("group member is not active in the workspace")
            })?;
        validate_role_change(principal, member.role, role)?;
        if member.role != role {
            state
                .backend
                .update_member_role(principal.tenant_id, principal.space_id, *user_id, role)
                .await?;
        }
    }
    Ok(())
}

async fn replace_group_members(
    state: &AppState,
    principal: Principal,
    role: Role,
    desired: &[UserId],
) -> Result<(), ScimError> {
    let members = state
        .backend
        .list_members(principal.tenant_id, principal.space_id)
        .await?;
    let desired_set: HashSet<UserId> = desired.iter().copied().collect();
    // Grant the desired role first so replacing the owner group can hand off
    // ownership without tripping the last-owner invariant.
    set_members_role(state, principal, role, &members, desired).await?;
    if role == Role::Member {
        return Ok(());
    }
    for member in members
        .iter()
        .filter(|member| member.role == role && !desired_set.contains(&member.user_id))
    {
        validate_role_change(principal, member.role, Role::Member)?;
        state
            .backend
            .update_member_role(
                principal.tenant_id,
                principal.space_id,
                member.user_id,
                Role::Member,
            )
            .await?;
    }
    Ok(())
}

fn validate_group_display_name(role: Role, display_name: Option<&str>) -> Result<(), ScimError> {
    if let Some(display_name) = display_name
        && !display_name
            .trim()
            .eq_ignore_ascii_case(role_group_name(role))
    {
        return Err(ScimError::mutability(format!(
            "group displayName is fixed to {}",
            role_group_name(role)
        )));
    }
    Ok(())
}

async fn apply_group_operation(
    state: &AppState,
    principal: Principal,
    role: Role,
    operation: &ScimPatchOperation,
) -> Result<(), ScimError> {
    let op = operation.op.trim().to_ascii_lowercase();
    if !matches!(op.as_str(), "add" | "replace" | "remove") {
        return Err(ScimError::invalid_value(format!(
            "unsupported patch operation `{}`",
            operation.op
        )));
    }
    let path = operation.path.as_deref().unwrap_or("").trim();
    if path.eq_ignore_ascii_case("displayName") {
        if op == "remove" {
            return Err(ScimError::invalid_path("displayName cannot be removed"));
        }
        let display_name = operation.value.as_ref().and_then(Value::as_str);
        return validate_group_display_name(role, display_name);
    }
    if path.eq_ignore_ascii_case("members") || path.is_empty() {
        let user_ids = parse_member_ids(operation.value.as_ref())?;
        match op.as_str() {
            "add" => {
                let members = state
                    .backend
                    .list_members(principal.tenant_id, principal.space_id)
                    .await?;
                set_members_role(state, principal, role, &members, &user_ids).await
            }
            "replace" => replace_group_members(state, principal, role, &user_ids).await,
            "remove" => {
                let members = state
                    .backend
                    .list_members(principal.tenant_id, principal.space_id)
                    .await?;
                if role == Role::Member {
                    return Ok(());
                }
                for user_id in user_ids {
                    let member = members
                        .iter()
                        .find(|member| member.user_id == user_id)
                        .ok_or_else(|| {
                            ScimError::invalid_value("group member is not active in the workspace")
                        })?;
                    if member.role == role {
                        validate_role_change(principal, member.role, Role::Member)?;
                        state
                            .backend
                            .update_member_role(
                                principal.tenant_id,
                                principal.space_id,
                                user_id,
                                Role::Member,
                            )
                            .await?;
                    }
                }
                Ok(())
            }
            _ => unreachable!(),
        }
    } else if let Some(user_id) = parse_member_path_id(path)? {
        if op != "remove" {
            return Err(ScimError::invalid_path(
                "a filtered member path only supports remove",
            ));
        }
        let members = state
            .backend
            .list_members(principal.tenant_id, principal.space_id)
            .await?;
        let member = members
            .iter()
            .find(|member| member.user_id == user_id)
            .ok_or_else(|| {
                ScimError::invalid_value("group member is not active in the workspace")
            })?;
        if member.role == role && role != Role::Member {
            validate_role_change(principal, member.role, Role::Member)?;
            state
                .backend
                .update_member_role(
                    principal.tenant_id,
                    principal.space_id,
                    user_id,
                    Role::Member,
                )
                .await?;
        }
        Ok(())
    } else {
        Err(ScimError::invalid_path(format!(
            "unsupported group path `{path}`"
        )))
    }
}

/// `PATCH /scim/v2/Groups/{id}`.
pub async fn patch_group(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    body: Result<Json<ScimPatchRequest>, JsonRejection>,
) -> Result<Response, ScimError> {
    let principal = authenticate(&state, &headers).await?;
    let role = parse_group_id(&id)?;
    let Json(request) = body.map_err(|error| ScimError::invalid_syntax(error.body_text()))?;
    if request.operations.is_empty() {
        return Err(ScimError::invalid_value("Operations must not be empty"));
    }
    for operation in &request.operations {
        apply_group_operation(&state, principal, role, operation).await?;
    }
    let _ = state
        .backend
        .record_audit(
            principal.tenant_id,
            principal.space_id,
            principal.user_id,
            "scim.group.update",
        )
        .await;
    Ok(json_response(
        StatusCode::OK,
        group_response(&state, principal, role).await?,
        None,
    ))
}

/// `PUT /scim/v2/Groups/{id}`.
pub async fn replace_group(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    body: Result<Json<ScimGroupInput>, JsonRejection>,
) -> Result<Response, ScimError> {
    let principal = authenticate(&state, &headers).await?;
    let role = parse_group_id(&id)?;
    let Json(input) = body.map_err(|error| ScimError::invalid_syntax(error.body_text()))?;
    validate_group_display_name(role, input.display_name.as_deref())?;
    let desired: Vec<UserId> = input
        .members
        .iter()
        .map(|member| {
            Uuid::parse_str(&member.value)
                .map(UserId::new)
                .map_err(|_| ScimError::invalid_value("group member value must be a UUID"))
        })
        .collect::<Result<_, _>>()?;
    replace_group_members(&state, principal, role, &desired).await?;
    let _ = state
        .backend
        .record_audit(
            principal.tenant_id,
            principal.space_id,
            principal.user_id,
            "scim.group.update",
        )
        .await;
    Ok(json_response(
        StatusCode::OK,
        group_response(&state, principal, role).await?,
        None,
    ))
}

/// `POST /scim/v2/Groups` — role groups are predefined per workspace.
pub async fn create_group(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Response, ScimError> {
    authenticate(&state, &headers).await?;
    Err(ScimError::mutability(
        "groups are predefined as Owner, Admin, Member, and Viewer",
    ))
}

/// `DELETE /scim/v2/Groups/{id}` — role groups cannot be deleted.
pub async fn delete_group(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Response, ScimError> {
    authenticate(&state, &headers).await?;
    parse_group_id(&id)?;
    Err(ScimError::mutability(
        "workspace role groups cannot be deleted",
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn user_filters_support_common_identity_provider_queries() {
        assert!(matches!(
            parse_user_filter("userName eq \"Ada@Example.com\"").unwrap(),
            UserFilter::UserName(value) if value == "ada@example.com"
        ));
        assert!(matches!(
            parse_user_filter("externalId eq \"employee 42\"").unwrap(),
            UserFilter::ExternalId(value) if value == "employee 42"
        ));
        assert!(matches!(
            parse_user_filter("active eq false").unwrap(),
            UserFilter::Active(false)
        ));
        assert!(parse_user_filter("displayName co \"Ada\"").is_err());
    }

    #[test]
    fn user_patch_accepts_scoped_and_object_operations() {
        let request: ScimPatchRequest = serde_json::from_value(json!({
            "Operations": [
                {"op": "replace", "path": "active", "value": false},
                {"op": "replace", "value": {"displayName": "Ada Lovelace"}}
            ]
        }))
        .unwrap();
        let update = user_patch_update(&request).unwrap();
        assert_eq!(update.active, Some(false));
        assert_eq!(update.display_name.as_deref(), Some("Ada Lovelace"));
    }

    #[test]
    fn member_path_parser_extracts_a_quoted_uuid() {
        let id = Uuid::new_v4();
        let path = format!("members[value eq \"{id}\"]");
        assert_eq!(parse_member_path_id(&path).unwrap(), Some(UserId::new(id)));
    }
}
