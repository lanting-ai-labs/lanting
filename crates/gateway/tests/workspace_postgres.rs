//! PostgreSQL-backed tests for the OIDC team and invitation lifecycle.

use std::sync::Arc;
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use lanting_auth::{AuthConfig, AuthState, AuthenticatedIdentity, PrincipalResolver};
use lanting_authz::Role;
use lanting_gateway::{
    AgentHookInput, AgentPatch, AgentStoreFilter, AgentStoreSort, ArtifactPatch, Backend,
    ComplianceSearchFilter, CreateSessionInput, NewArtifactInput, NewMcpServerInput,
    NewProjectInput, NewSkillInput, NewTaskInput, NewUserFileInput, PgAccessTokenResolver,
    PgBackend, PgPrincipalResolver, PublishSiteInput, RunOptions, SamlLoginCompletion,
    ScimTokenAuth, ScimUserUpdate, SessionFilter, SkillPatchInput, WorkspaceImportInput,
};
use lanting_store::{
    DocumentStatus, Store, agents, artifacts, audit, chunks, collections, crypto::Cipher,
    documents, github_connections, hooks, identities, integrations, memberships, memories,
    messages, notifications, projects, prompts, runs, schedule, service_accounts, sessions, spaces,
    task_webhooks, tasks, tenants, user_files, users,
};
use lanting_types::{Part, RunStatus, TenantId, UserId};
use serde_json::json;
use uuid::Uuid;

const TEST_DATABASE_URL_ENV: &str = "LANTING_TEST_DATABASE_URL";
const TEST_APP_DATABASE_URL_ENV: &str = "LANTING_TEST_APP_DATABASE_URL";

#[tokio::test]
async fn saml_login_provisions_identity_and_consumes_code_once() {
    let Some(url) = std::env::var(TEST_DATABASE_URL_ENV)
        .ok()
        .filter(|value| !value.trim().is_empty())
    else {
        println!("skipping: set {TEST_DATABASE_URL_ENV} to run workspace PostgreSQL tests");
        return;
    };
    let store = Store::connect(&url).await.expect("connect test database");
    let tenant = TenantId::new(Uuid::new_v4());
    let mut tx = store.begin_tenant(tenant).await.expect("begin tenant");
    tenants::create(&mut tx, &format!("saml-{tenant}"), "SAML Test")
        .await
        .expect("create tenant");
    tx.commit().await.expect("commit tenant");

    let backend = PgBackend::new(store.clone());
    let code_hash = "a".repeat(64);
    let input = SamlLoginCompletion {
        tenant_id: tenant,
        issuer: "saml:https://idp.example.invalid".to_owned(),
        subject: "subject-123".to_owned(),
        email: format!("saml-{tenant}@example.invalid"),
        display_name: "SAML User".to_owned(),
        assertion_id: format!("assertion-{tenant}"),
        replay_until: chrono::Utc::now() + chrono::Duration::minutes(5),
        code_hash: code_hash.clone(),
        redirect_uri: "lanting://auth/callback".to_owned(),
        client_state: "client-state-123456".to_owned(),
        code_expires_at: chrono::Utc::now() + chrono::Duration::minutes(1),
    };
    let user_id = backend
        .complete_saml_login(input.clone())
        .await
        .expect("complete SAML login")
        .expect("first assertion is accepted");
    assert!(
        backend
            .complete_saml_login(input)
            .await
            .expect("replay attempt")
            .is_none(),
        "the same assertion id must be rejected as a replay"
    );

    let mut tx = store.begin_tenant(tenant).await.expect("begin tenant");
    let user = identities::find_user(&mut tx, "saml:https://idp.example.invalid", "subject-123")
        .await
        .expect("find SAML identity")
        .expect("SAML identity is bound");
    assert_eq!(user.id, user_id);
    tx.commit().await.expect("commit identity read");

    let code = backend
        .consume_saml_auth_code(&code_hash)
        .await
        .expect("consume code")
        .expect("first code exchange succeeds");
    assert_eq!(code.user_id, user_id);
    assert!(
        backend
            .consume_saml_auth_code(&code_hash)
            .await
            .expect("consume code again")
            .is_none(),
        "SAML codes must be one-time"
    );
}

#[tokio::test]
async fn mcp_app_widget_call_proxies_authenticated_tool_requests() {
    let Some(url) = std::env::var(TEST_DATABASE_URL_ENV)
        .ok()
        .filter(|value| !value.trim().is_empty())
    else {
        println!("skipping: set {TEST_DATABASE_URL_ENV} to run workspace PostgreSQL tests");
        return;
    };
    let store = Store::connect(&url).await.expect("connect test database");
    let tenant = TenantId::new(Uuid::new_v4());
    let mut tx = store.begin_tenant(tenant).await.expect("begin tenant");
    tenants::create(&mut tx, &format!("mcp-{tenant}"), "MCP Test")
        .await
        .expect("create tenant");
    let space = spaces::create(&mut tx, "General")
        .await
        .expect("create space");
    let user = users::upsert_by_email(
        &mut tx,
        &format!("mcp-{}@example.invalid", Uuid::new_v4()),
        "MCP User",
    )
    .await
    .expect("create user");
    tx.commit().await.expect("commit");

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind MCP test server");
    let address = listener.local_addr().expect("MCP test server address");
    let app =
        axum::Router::new().route(
            "/mcp",
            axum::routing::post(
                |headers: axum::http::HeaderMap,
                 axum::Json(body): axum::Json<serde_json::Value>| async move {
                    assert_eq!(
                        headers
                            .get("authorization")
                            .and_then(|value| value.to_str().ok()),
                        Some("Bearer placeholder-token")
                    );
                    assert_eq!(body["method"], json!("tools/call"));
                    axum::Json(json!({
                        "jsonrpc": "2.0",
                        "id": body["id"],
                        "result": {
                            "content": [{"type": "text", "text": "called forecast"}],
                            "structuredContent": {"arguments": body["params"]["arguments"]},
                            "isError": false
                        }
                    }))
                },
            ),
        );
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    let backend = PgBackend::new(store).with_cipher(Some(Cipher::from_bytes(&[0x22; 32]).unwrap()));
    backend
        .create_mcp_server(
            tenant,
            space.id,
            NewMcpServerInput {
                name: "weather".to_owned(),
                transport: "http".to_owned(),
                endpoint: Some(format!("http://{address}/mcp")),
                command: None,
                args: json!([]),
                bearer: Some("placeholder-token".to_owned()),
                oauth_enabled: false,
                oauth_client_id: None,
                allowed_tools: vec!["forecast".to_owned()],
                approval_policy: "auto".to_owned(),
                enabled: true,
            },
        )
        .await
        .expect("register MCP server");
    let result = backend
        .call_mcp_app_tool(
            tenant,
            space.id,
            user.id,
            "mcp:weather:forecast",
            json!({"city": "Shanghai"}),
            false,
        )
        .await
        .expect("call MCP App tool");
    assert_eq!(result["content"][0]["text"], json!("called forecast"));
    assert_eq!(
        result["structuredContent"]["arguments"]["city"],
        json!("Shanghai")
    );
}

#[tokio::test]
async fn mcp_app_widget_refreshes_and_persists_account_tokens() {
    let Some(url) = std::env::var(TEST_DATABASE_URL_ENV)
        .ok()
        .filter(|value| !value.trim().is_empty())
    else {
        println!("skipping: set {TEST_DATABASE_URL_ENV} to run workspace PostgreSQL tests");
        return;
    };
    let store = Store::connect(&url).await.expect("connect test database");
    let tenant = TenantId::new(Uuid::new_v4());
    let cipher = Cipher::from_bytes(&[0x44; 32]).expect("test cipher");
    let (expired_ciphertext, expired_nonce) = cipher
        .encrypt(b"expired-access-token")
        .expect("encrypt expired access token");
    let (refresh_ciphertext, refresh_nonce) = cipher
        .encrypt(b"old-refresh-token")
        .expect("encrypt refresh token");

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind OAuth MCP test server");
    let address = listener
        .local_addr()
        .expect("OAuth MCP test server address");
    let app = axum::Router::new()
        .route(
            "/token",
            axum::routing::post(|body: String| async move {
                assert!(body.contains("grant_type=refresh_token"));
                assert!(body.contains("refresh_token=old-refresh-token"));
                axum::Json(json!({
                    "access_token": "fresh-access-token",
                    "token_type": "Bearer",
                    "expires_in": 3600,
                    "refresh_token": "fresh-refresh-token",
                    "scope": "read"
                }))
            }),
        )
        .route(
            "/mcp",
            axum::routing::post(
                |headers: axum::http::HeaderMap,
                 axum::Json(body): axum::Json<serde_json::Value>| async move {
                    assert_eq!(
                        headers
                            .get("authorization")
                            .and_then(|value| value.to_str().ok()),
                        Some("Bearer fresh-access-token")
                    );
                    assert_eq!(body["method"], json!("tools/call"));
                    axum::Json(json!({
                        "jsonrpc": "2.0",
                        "id": body["id"],
                        "result": {
                            "content": [{"type": "text", "text": "refreshed forecast"}],
                            "isError": false
                        }
                    }))
                },
            ),
        );
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    let mut tx = store.begin_tenant(tenant).await.expect("begin tenant");
    tenants::create(
        &mut tx,
        &format!("mcp-refresh-{tenant}"),
        "MCP Refresh Test",
    )
    .await
    .expect("create tenant");
    let space = spaces::create(&mut tx, "General")
        .await
        .expect("create space");
    let user = users::upsert_by_email(
        &mut tx,
        &format!("mcp-refresh-{}@example.invalid", Uuid::new_v4()),
        "MCP Refresh User",
    )
    .await
    .expect("create user");
    let metadata = json!({
        "enabled": true,
        "client_id": "client-id",
        "authorization_endpoint": format!("http://{address}/authorize"),
        "token_endpoint": format!("http://{address}/token"),
        "token_endpoint_auth_method": "none",
        "scopes": ["read"]
    });
    let server = integrations::create_mcp_server(
        &mut tx,
        integrations::NewMcpServer {
            space_id: space.id,
            name: "oauth-widget",
            transport: "http",
            endpoint: Some(&format!("http://{address}/mcp")),
            command: None,
            args: json!([]),
            bearer_ciphertext: None,
            bearer_nonce: None,
            oauth: &metadata,
            allowed_tools: &["forecast".to_owned()],
            approval_policy: "auto",
        },
    )
    .await
    .expect("create OAuth MCP server");
    let connection_id = Uuid::new_v4();
    integrations::upsert_mcp_user_oauth_account(
        &mut tx,
        integrations::NewMcpUserOAuthAccount {
            id: connection_id,
            mcp_server_id: server.id,
            user_id: user.id,
            label: "Work",
            account_hint: "work.example.invalid",
            oauth: &json!({
                "access_token_ciphertext": URL_SAFE_NO_PAD.encode(&expired_ciphertext),
                "access_token_nonce": URL_SAFE_NO_PAD.encode(&expired_nonce),
                "refresh_token_ciphertext": URL_SAFE_NO_PAD.encode(&refresh_ciphertext),
                "refresh_token_nonce": URL_SAFE_NO_PAD.encode(&refresh_nonce),
                "token_type": "Bearer",
                "scope": "read",
                "expires_at": 1,
                "connected_at": 1
            }),
        },
    )
    .await
    .expect("store expired OAuth account");
    tx.commit().await.expect("commit tenant");

    let backend = PgBackend::new(store.clone()).with_cipher(Some(cipher.clone()));
    let result = backend
        .call_mcp_app_tool(
            tenant,
            space.id,
            user.id,
            "mcp:oauth-widget:forecast",
            json!({"city": "Shanghai"}),
            false,
        )
        .await
        .expect("call MCP App tool with refreshed token");
    assert_eq!(result["content"][0]["text"], json!("refreshed forecast"));

    let mut tx = store
        .begin_tenant(tenant)
        .await
        .expect("begin account read");
    let account =
        integrations::get_mcp_user_oauth_account(&mut tx, server.id, user.id, connection_id)
            .await
            .expect("reload refreshed account")
            .expect("account remains stored");
    let stored = lanting_mcp::oauth::StoredOAuth::from_value(&account.oauth);
    let access_ciphertext = URL_SAFE_NO_PAD
        .decode(stored.access_token_ciphertext.expect("access ciphertext"))
        .expect("decode access ciphertext");
    let access_nonce = URL_SAFE_NO_PAD
        .decode(stored.access_token_nonce.expect("access nonce"))
        .expect("decode access nonce");
    let access_token = cipher
        .decrypt(&access_ciphertext, &access_nonce)
        .expect("decrypt refreshed access token");
    assert_eq!(access_token, b"fresh-access-token");
    let refresh_ciphertext = URL_SAFE_NO_PAD
        .decode(stored.refresh_token_ciphertext.expect("refresh ciphertext"))
        .expect("decode refresh ciphertext");
    let refresh_nonce = URL_SAFE_NO_PAD
        .decode(stored.refresh_token_nonce.expect("refresh nonce"))
        .expect("decode refresh nonce");
    let refresh_token = cipher
        .decrypt(&refresh_ciphertext, &refresh_nonce)
        .expect("decrypt refreshed refresh token");
    assert_eq!(refresh_token, b"fresh-refresh-token");
    tx.commit().await.expect("commit account read");
}

#[tokio::test]
async fn mcp_multi_account_state_roundtrips_and_validates_run_selection() {
    let Some(url) = std::env::var(TEST_DATABASE_URL_ENV)
        .ok()
        .filter(|value| !value.trim().is_empty())
    else {
        println!("skipping: set {TEST_DATABASE_URL_ENV} to run workspace PostgreSQL tests");
        return;
    };
    let store = Store::connect(&url).await.expect("connect test database");
    let tenant = TenantId::new(Uuid::new_v4());
    let mut tx = store.begin_tenant(tenant).await.expect("begin tenant");
    tenants::create(
        &mut tx,
        &format!("mcp-accounts-{tenant}"),
        "MCP Accounts Test",
    )
    .await
    .expect("create tenant");
    let space = spaces::create(&mut tx, "General")
        .await
        .expect("create space");
    let user = users::upsert_by_email(
        &mut tx,
        &format!("mcp-accounts-{}@example.invalid", Uuid::new_v4()),
        "MCP Account User",
    )
    .await
    .expect("create user");
    let session = sessions::create(
        &mut tx,
        sessions::NewSession {
            space_id: space.id,
            project_id: None,
            title: "MCP accounts",
            temporary: false,
            group_chat: false,
            created_by_user_id: Some(user.id),
        },
    )
    .await
    .expect("create session");
    tx.commit().await.expect("commit tenant");

    let backend = PgBackend::new(store.clone())
        .with_cipher(Some(Cipher::from_bytes(&[0x33; 32]).expect("test cipher")));
    let server = backend
        .create_mcp_server(
            tenant,
            space.id,
            NewMcpServerInput {
                name: "accounts".to_owned(),
                transport: "http".to_owned(),
                endpoint: Some("https://mcp.example.invalid/accounts".to_owned()),
                command: None,
                args: json!([]),
                bearer: None,
                oauth_enabled: true,
                oauth_client_id: Some("client-id".to_owned()),
                allowed_tools: Vec::new(),
                approval_policy: "ask".to_owned(),
                enabled: true,
            },
        )
        .await
        .expect("register OAuth MCP server");

    let personal_id = Uuid::new_v4();
    let work_id = Uuid::new_v4();
    let mut tx = store.begin_tenant(tenant).await.expect("begin account tx");
    integrations::upsert_mcp_user_oauth_account(
        &mut tx,
        integrations::NewMcpUserOAuthAccount {
            id: personal_id,
            mcp_server_id: server.id,
            user_id: user.id,
            label: "Personal",
            account_hint: "personal.example.invalid",
            oauth: &json!({
                "access_token_ciphertext": "personal-cipher",
                "access_token_nonce": "personal-nonce"
            }),
        },
    )
    .await
    .expect("store personal account");
    integrations::upsert_mcp_user_oauth_account(
        &mut tx,
        integrations::NewMcpUserOAuthAccount {
            id: work_id,
            mcp_server_id: server.id,
            user_id: user.id,
            label: "Work",
            account_hint: "work.example.invalid",
            oauth: &json!({
                "access_token_ciphertext": "work-cipher",
                "access_token_nonce": "work-nonce"
            }),
        },
    )
    .await
    .expect("store work account");
    tx.commit().await.expect("commit accounts");

    let listed = backend
        .list_mcp_servers(tenant, space.id, user.id)
        .await
        .expect("list MCP servers");
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].oauth_connections.len(), 2);
    assert_eq!(listed[0].oauth_default_connection_id, Some(personal_id));

    let selected = backend
        .set_default_mcp_oauth_account(tenant, user.id, server.id, work_id)
        .await
        .expect("select default account");
    assert_eq!(selected.oauth_default_connection_id, Some(work_id));
    assert!(
        selected
            .oauth_connections
            .iter()
            .any(|connection| connection.id == work_id && connection.is_default)
    );

    let parts = [Part::Text {
        text: "use work".to_owned(),
    }];
    let mut selected_accounts = serde_json::Map::new();
    selected_accounts.insert(server.id.to_string(), json!(work_id));
    let run = backend
        .create_run(
            tenant,
            space.id,
            session.id,
            &parts,
            RunOptions {
                actor_user_id: Some(user.id),
                budget: Some(json!({
                    "mcp_accounts": selected_accounts
                })),
                ..RunOptions::default()
            },
        )
        .await
        .expect("create run with selected account");
    let mut tx = store.begin_tenant(tenant).await.expect("begin run tx");
    let stored = runs::get(&mut tx, run.id).await.expect("load run");
    assert_eq!(
        stored.budget["mcp_accounts"][server.id.to_string()],
        json!(work_id)
    );
    tx.commit().await.expect("commit run read");

    let mut invalid_accounts = serde_json::Map::new();
    invalid_accounts.insert(server.id.to_string(), json!(Uuid::new_v4()));
    let error = backend
        .create_run(
            tenant,
            space.id,
            session.id,
            &parts,
            RunOptions {
                actor_user_id: Some(user.id),
                budget: Some(json!({
                    "mcp_accounts": invalid_accounts
                })),
                ..RunOptions::default()
            },
        )
        .await
        .expect_err("unknown MCP account must be rejected");
    assert!(error.is_not_found());

    let remaining = backend
        .disconnect_mcp_oauth_account(tenant, user.id, server.id, work_id)
        .await
        .expect("disconnect selected account");
    assert_eq!(remaining.oauth_connections.len(), 1);
    assert_eq!(remaining.oauth_default_connection_id, Some(personal_id));
}

#[tokio::test]
async fn github_connection_validates_and_encrypts_the_access_token() {
    let Some(url) = std::env::var(TEST_DATABASE_URL_ENV)
        .ok()
        .filter(|value| !value.trim().is_empty())
    else {
        println!("skipping: set {TEST_DATABASE_URL_ENV} to run workspace PostgreSQL tests");
        return;
    };
    let store = Store::connect(&url).await.expect("connect test database");
    let tenant = TenantId::new(Uuid::new_v4());
    let mut tx = store.begin_tenant(tenant).await.expect("begin tenant");
    tenants::create(&mut tx, &format!("github-{tenant}"), "GitHub Test")
        .await
        .expect("create tenant");
    let space = spaces::create(&mut tx, "General")
        .await
        .expect("create space");
    let user = users::upsert_by_email(
        &mut tx,
        &format!("github-{}@example.invalid", Uuid::new_v4()),
        "GitHub User",
    )
    .await
    .expect("create user");
    tx.commit().await.expect("commit tenant");

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind GitHub test server");
    let address = listener.local_addr().expect("GitHub test server address");
    let app = axum::Router::new().route(
        "/user",
        axum::routing::get(|headers: axum::http::HeaderMap| async move {
            assert_eq!(
                headers
                    .get("authorization")
                    .and_then(|value| value.to_str().ok()),
                Some("Bearer placeholder-github-token")
            );
            axum::Json(json!({
                "login": "octo-test",
                "name": "Octo Test",
                "avatar_url": "https://avatars.example.invalid/octo-test"
            }))
        }),
    );
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    let cipher = Cipher::from_bytes(&[0x55; 32]).expect("test cipher");
    let backend = PgBackend::new(store.clone())
        .with_cipher(Some(cipher.clone()))
        .with_github_api_url(format!("http://{address}"));
    let connected = backend
        .connect_github_connection(tenant, space.id, user.id, "placeholder-github-token")
        .await
        .expect("connect GitHub");
    assert!(connected.connected);
    assert_eq!(connected.login.as_deref(), Some("octo-test"));
    assert_eq!(connected.display_name.as_deref(), Some("Octo Test"));

    let mut tx = store.begin_tenant(tenant).await.expect("begin secret read");
    let secret = github_connections::get_secret(&mut tx, space.id, user.id)
        .await
        .expect("load GitHub secret")
        .expect("GitHub secret exists");
    let token = cipher
        .decrypt(&secret.ciphertext, &secret.nonce)
        .expect("decrypt GitHub token");
    assert_eq!(token, b"placeholder-github-token");
    tx.commit().await.expect("commit secret read");

    let loaded = backend
        .get_github_connection(tenant, space.id, user.id)
        .await
        .expect("load GitHub connection");
    assert_eq!(loaded.login.as_deref(), Some("octo-test"));
    let disconnected = backend
        .disconnect_github_connection(tenant, space.id, user.id)
        .await
        .expect("disconnect GitHub");
    assert!(!disconnected.connected);
    let mut tx = store.begin_tenant(tenant).await.expect("begin delete read");
    assert_eq!(
        github_connections::get_secret(&mut tx, space.id, user.id)
            .await
            .expect("reload GitHub secret"),
        None
    );
    tx.commit().await.expect("commit delete read");
}

#[tokio::test]
async fn workspace_import_restores_supported_setup_without_overwriting() {
    let Some(url) = std::env::var(TEST_DATABASE_URL_ENV)
        .ok()
        .filter(|value| !value.trim().is_empty())
    else {
        println!("skipping: set {TEST_DATABASE_URL_ENV} to run workspace PostgreSQL tests");
        return;
    };
    let store = Store::connect(&url).await.expect("connect test database");
    let tenant = TenantId::new(Uuid::new_v4());
    let mut tx = store.begin_tenant(tenant).await.expect("begin tenant");
    tenants::create(&mut tx, &format!("import-{tenant}"), "Import Test")
        .await
        .expect("create tenant");
    let space = spaces::create(&mut tx, "General")
        .await
        .expect("create space");
    let user = users::upsert_by_email(
        &mut tx,
        &format!("import-{tenant}@example.invalid"),
        "Import User",
    )
    .await
    .expect("create user");
    memberships::upsert(&mut tx, space.id, user.id, Role::Member)
        .await
        .expect("grant member");
    tx.commit().await.expect("commit seed");

    let input: WorkspaceImportInput = serde_json::from_value(json!({
        "source": "cursor",
        "payload": {
            "custom_instructions": "Always run focused tests.",
            "projects": [{
                "name": "Imported project",
                "instructions": "Use Rust",
                "default_model": "mock-model"
            }],
            "chats": [{
                "title": "Imported chat",
                "project": "Imported project",
                "messages": [
                    {"role": "user", "content": "Hello"},
                    {"role": "assistant", "content": "Hi"}
                ]
            }],
            "memories": [{"content": "Prefers concise answers", "pinned": true}],
            "prompts": [{"title": "Review", "body": "Review this change"}],
            "skills": [{
                "name": "concise-writer",
                "description": "Writes concise copy",
                "version": "1.0.0",
                "body": "Write clearly and concisely."
            }],
            "mcp_servers": [{
                "name": "docs",
                "transport": "http",
                "endpoint": "https://mcp.example.invalid/mcp",
                "approval_policy": "ask"
            }],
            "hooks": [{
                "name": "prompt-audit",
                "event": "UserPromptSubmit",
                "handler_type": "command",
                "command": "jq -e '.prompt | length > 0'",
                "timeout_secs": 30
            }],
            "agents": [{
                "name": "reviewer",
                "description": "Reviews code",
                "system_prompt": "Review changes carefully.",
                "model": "mock-model"
            }]
        }
    }))
    .expect("deserialize import input");
    let backend = PgBackend::new(store.clone());
    let preview = backend
        .preview_workspace_import(tenant, space.id, user.id, &input)
        .await
        .expect("preview import");
    assert_eq!(preview.counts.projects, 1);
    assert_eq!(preview.counts.messages, 2);
    assert!(
        preview
            .needs_setup
            .iter()
            .any(|value| value.contains("credentials"))
    );

    let result = backend
        .import_workspace(tenant, space.id, user.id, input.clone())
        .await
        .expect("import workspace");
    assert_eq!(result.imported.custom_instructions, 1);
    assert_eq!(result.imported.projects, 1);
    assert_eq!(result.imported.chats, 1);
    assert_eq!(result.imported.messages, 2);
    assert_eq!(result.imported.memories, 1);
    assert_eq!(result.imported.prompts, 1);
    assert_eq!(result.imported.skills, 1);
    assert_eq!(result.imported.mcp_servers, 1);
    assert_eq!(result.imported.hooks, 1);
    assert_eq!(result.imported.agents, 1);
    assert_eq!(result.session_ids.len(), 1);

    let mut tx = store.begin_tenant(tenant).await.expect("begin import read");
    let stored_user = users::get(&mut tx, user.id).await.expect("reload user");
    assert_eq!(
        stored_user.preferences["custom_instructions"],
        json!("Always run focused tests.")
    );
    let projects = projects::list(&mut tx, Some(space.id), 20)
        .await
        .expect("list projects");
    assert_eq!(projects.len(), 1);
    assert_eq!(projects[0].name, "Imported project");
    let sessions = sessions::list(
        &mut tx,
        lanting_store::sessions::SessionFilter {
            space_id: Some(space.id),
            project_id: None,
            archived: None,
            limit: 20,
            offset: 0,
        },
    )
    .await
    .expect("list imported sessions");
    assert_eq!(sessions.len(), 1);
    assert_eq!(sessions[0].project_id, Some(projects[0].id));
    let messages = messages::list_by_session(&mut tx, sessions[0].id, 20)
        .await
        .expect("list imported messages");
    assert_eq!(messages.len(), 2);
    assert_eq!(
        memories::list_for_user(&mut tx, space.id, user.id)
            .await
            .expect("list imported memories")
            .len(),
        1
    );
    assert_eq!(
        prompts::list(&mut tx, space.id, user.id)
            .await
            .expect("list imported prompts")
            .len(),
        1
    );
    assert_eq!(
        integrations::list_skills(&mut tx, space.id)
            .await
            .expect("list imported skills")
            .len(),
        1
    );
    let mcp = integrations::list_mcp_servers(&mut tx, space.id)
        .await
        .expect("list imported MCP servers");
    assert_eq!(mcp.len(), 1);
    assert_eq!(mcp[0].name, "docs");
    assert!(!mcp[0].has_bearer);
    assert_eq!(
        hooks::list(&mut tx, space.id)
            .await
            .expect("list imported hooks")
            .len(),
        1
    );
    assert_eq!(
        agents::list(&mut tx, space.id)
            .await
            .expect("list imported agents")
            .len(),
        1
    );
    tx.commit().await.expect("commit import read");

    let second = backend
        .import_workspace(tenant, space.id, user.id, input)
        .await
        .expect("reimport workspace");
    assert_eq!(second.imported.projects, 0);
    assert_eq!(second.skipped.custom_instructions, 1);
    assert_eq!(second.skipped.projects, 1);
    assert_eq!(second.skipped.chats, 1);
    assert_eq!(second.skipped.messages, 2);
    assert_eq!(second.skipped.memories, 1);
    assert_eq!(second.skipped.prompts, 1);
    assert_eq!(second.skipped.skills, 1);
    assert_eq!(second.skipped.mcp_servers, 1);
    assert_eq!(second.skipped.hooks, 1);
    assert_eq!(second.skipped.agents, 1);
}

#[tokio::test]
async fn managed_hooks_roundtrip_in_postgres() {
    let Some(url) = std::env::var(TEST_DATABASE_URL_ENV)
        .ok()
        .filter(|value| !value.trim().is_empty())
    else {
        println!("skipping: set {TEST_DATABASE_URL_ENV} to run workspace PostgreSQL tests");
        return;
    };
    let store = Store::connect(&url).await.expect("connect test database");
    let tenant = TenantId::new(Uuid::new_v4());
    let mut tx = store.begin_tenant(tenant).await.expect("begin tenant");
    tenants::create(&mut tx, &format!("hooks-{tenant}"), "Hooks Test")
        .await
        .expect("create tenant");
    let space = spaces::create(&mut tx, "General")
        .await
        .expect("create space");
    let user = users::upsert_by_email(
        &mut tx,
        &format!("hooks-{}@example.invalid", Uuid::new_v4()),
        "Hook Admin",
    )
    .await
    .expect("create user");
    tx.commit().await.expect("commit tenant");

    let backend = PgBackend::new(store);
    let created = backend
        .create_agent_hook(
            tenant,
            space.id,
            user.id,
            AgentHookInput {
                name: "shell-policy".to_owned(),
                event: "PreToolUse".to_owned(),
                matcher: "^Bash$".to_owned(),
                handler_type: "mcp_tool".to_owned(),
                server_name: Some("scanner".to_owned()),
                tool_name: Some("scan_command".to_owned()),
                command: None,
                input_template: json!({"command": "${tool_input.command}"}),
                timeout_secs: 30,
                enabled: true,
            },
        )
        .await
        .expect("create managed hook");
    assert_eq!(created.name, "shell-policy");
    assert!(created.enabled);

    let listed = backend
        .list_agent_hooks(tenant, space.id)
        .await
        .expect("list managed hooks");
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].id, created.id);

    let updated = backend
        .update_agent_hook(
            tenant,
            created.id,
            AgentHookInput {
                name: "shell-policy".to_owned(),
                event: "PreToolUse".to_owned(),
                matcher: "computer_.*".to_owned(),
                handler_type: "mcp_tool".to_owned(),
                server_name: Some("scanner".to_owned()),
                tool_name: Some("scan_command".to_owned()),
                command: None,
                input_template: json!({"command": "${tool_input.command}"}),
                timeout_secs: 45,
                enabled: false,
            },
        )
        .await
        .expect("update managed hook");
    assert!(!updated.enabled);
    assert_eq!(updated.timeout_secs, 45);

    let command = backend
        .create_agent_hook(
            tenant,
            space.id,
            user.id,
            AgentHookInput {
                name: "prompt-policy".to_owned(),
                event: "UserPromptSubmit".to_owned(),
                matcher: String::new(),
                handler_type: "command".to_owned(),
                server_name: None,
                tool_name: None,
                command: Some("jq -e '.prompt | length > 0'".to_owned()),
                input_template: json!({}),
                timeout_secs: 120,
                enabled: true,
            },
        )
        .await
        .expect("create command hook");
    assert_eq!(command.handler_type, "command");
    assert_eq!(
        command.command.as_deref(),
        Some("jq -e '.prompt | length > 0'")
    );
    assert!(command.server_name.is_none());
    assert!(command.tool_name.is_none());

    backend
        .delete_agent_hook(tenant, created.id)
        .await
        .expect("delete managed hook");
    let remaining = backend
        .list_agent_hooks(tenant, space.id)
        .await
        .expect("list hooks after delete");
    assert_eq!(remaining.len(), 1);
    assert_eq!(remaining[0].id, command.id);
}

#[tokio::test]
async fn composer_prediction_reads_pg_messages_and_uses_the_mock_model() {
    let Some(url) = std::env::var(TEST_DATABASE_URL_ENV)
        .ok()
        .filter(|value| !value.trim().is_empty())
    else {
        println!("skipping: set {TEST_DATABASE_URL_ENV} to run workspace PostgreSQL tests");
        return;
    };
    let store = Store::connect(&url).await.expect("connect test database");
    let tenant = TenantId::new(Uuid::new_v4());
    let mut tx = store.begin_tenant(tenant).await.expect("begin tenant");
    tenants::create(&mut tx, &format!("prediction-{tenant}"), "Prediction Test")
        .await
        .expect("create tenant");
    let space = spaces::create(&mut tx, "General")
        .await
        .expect("create space");
    let session = sessions::create(
        &mut tx,
        sessions::NewSession {
            space_id: space.id,
            project_id: None,
            title: "Prediction",
            temporary: false,
            group_chat: false,
            created_by_user_id: None,
        },
    )
    .await
    .expect("create session");
    tx.commit().await.expect("commit tenant");

    for (role, text) in [
        (lanting_types::Role::User, "Summarize the release notes"),
        (
            lanting_types::Role::Assistant,
            "The release adds a new composer feature.",
        ),
    ] {
        let parts = vec![Part::Text {
            text: text.to_owned(),
        }];
        let mut message_tx = store
            .begin_tenant(tenant)
            .await
            .expect("begin message transaction");
        messages::insert(
            &mut message_tx,
            messages::NewMessage {
                session_id: session.id,
                role,
                parts: &parts,
                run_id: None,
            },
        )
        .await
        .expect("insert message");
        message_tx.commit().await.expect("commit message");
        tokio::time::sleep(Duration::from_millis(2)).await;
    }

    let backend = PgBackend::new(store);
    let prediction = backend
        .predict_session_message(tenant, space.id, session.id, Some("mock-model"))
        .await
        .expect("predict next message");
    assert_eq!(prediction.model, "mock-model");
    assert_eq!(
        prediction.suggestion.as_deref(),
        Some("Turn that into an action list")
    );
}

#[tokio::test]
async fn skill_edits_roundtrip_in_postgres() {
    let Some(url) = std::env::var(TEST_DATABASE_URL_ENV)
        .ok()
        .filter(|value| !value.trim().is_empty())
    else {
        println!("skipping: set {TEST_DATABASE_URL_ENV} to run workspace PostgreSQL tests");
        return;
    };
    let store = Store::connect(&url).await.expect("connect test database");
    let tenant = TenantId::new(Uuid::new_v4());
    let mut tx = store.begin_tenant(tenant).await.expect("begin tenant");
    tenants::create(&mut tx, &format!("skills-{tenant}"), "Skills Test")
        .await
        .expect("create tenant");
    let space = spaces::create(&mut tx, "General")
        .await
        .expect("create space");
    tx.commit().await.expect("commit tenant");

    let backend = PgBackend::new(store);
    let imported = backend
        .import_skills(
            tenant,
            space.id,
            vec![NewSkillInput {
                name: "demo".to_owned(),
                description: "Demo skill".to_owned(),
                version: "1.0.0".to_owned(),
                body: "Use it carefully.".to_owned(),
                scripts: Vec::new(),
                assets: Vec::new(),
                ui_package: None,
                source_url: None,
            }],
        )
        .await
        .expect("import skill");
    let updated = backend
        .update_skill(
            tenant,
            space.id,
            imported[0].id,
            SkillPatchInput {
                name: Some("demo-v2".to_owned()),
                description: Some("Updated skill".to_owned()),
                version: Some("2.0.0".to_owned()),
                body: Some("New instructions".to_owned()),
                enabled: Some(false),
            },
        )
        .await
        .expect("update skill");
    assert_eq!(updated.name, "demo-v2");
    assert_eq!(updated.description, "Updated skill");
    assert_eq!(updated.version, "2.0.0");
    assert_eq!(updated.body, "New instructions");
    assert!(!updated.enabled);
}

#[tokio::test]
async fn artifact_comments_roundtrip_in_postgres() {
    let Some(url) = std::env::var(TEST_DATABASE_URL_ENV)
        .ok()
        .filter(|value| !value.trim().is_empty())
    else {
        println!("skipping: set {TEST_DATABASE_URL_ENV} to run workspace PostgreSQL tests");
        return;
    };
    let store = Store::connect(&url).await.expect("connect test database");
    let tenant = TenantId::new(Uuid::new_v4());
    let mut tx = store.begin_tenant(tenant).await.expect("begin tenant");
    tenants::create(&mut tx, &format!("comments-{tenant}"), "Comments Test")
        .await
        .expect("create tenant");
    let space = spaces::create(&mut tx, "General")
        .await
        .expect("create space");
    let user = users::upsert_by_email(
        &mut tx,
        &format!("comments-{}@example.invalid", Uuid::new_v4()),
        "Commenter",
    )
    .await
    .expect("create user");
    let session = sessions::create(
        &mut tx,
        sessions::NewSession {
            space_id: space.id,
            project_id: None,
            title: "Comments",
            temporary: false,
            group_chat: false,
            created_by_user_id: Some(user.id),
        },
    )
    .await
    .expect("create session");
    let artifact = artifacts::create(
        &mut tx,
        artifacts::NewArtifact {
            space_id: space.id,
            session_id: session.id,
            run_id: None,
            message_id: None,
            user_id: Some(user.id),
            title: "Notes",
            kind: "document",
            language: "markdown",
            content: "body",
        },
    )
    .await
    .expect("create artifact");
    tx.commit().await.expect("commit tenant");

    let backend = PgBackend::new(store);
    let comment = backend
        .create_artifact_comment(
            tenant,
            space.id,
            artifact.id,
            user.id,
            "@ChatGPT shorten this",
        )
        .await
        .expect("create comment");
    assert_eq!(comment.author_name, "Commenter");
    assert!(!comment.resolved);
    let listed = backend
        .list_artifact_comments(tenant, space.id, artifact.id)
        .await
        .expect("list comments");
    assert_eq!(listed.len(), 1);
    let resolved = backend
        .resolve_artifact_comment(tenant, space.id, artifact.id, comment.id, true, user.id)
        .await
        .expect("resolve comment");
    assert!(resolved.resolved);
    backend
        .delete_artifact_comment(tenant, space.id, artifact.id, comment.id)
        .await
        .expect("delete comment");
    assert!(
        backend
            .list_artifact_comments(tenant, space.id, artifact.id)
            .await
            .expect("list after delete")
            .is_empty()
    );
}

#[tokio::test]
async fn oidc_membership_and_invitation_flow_uses_postgres() {
    let Some(url) = std::env::var(TEST_DATABASE_URL_ENV)
        .ok()
        .filter(|value| !value.trim().is_empty())
    else {
        println!("skipping: set {TEST_DATABASE_URL_ENV} to run workspace PostgreSQL tests");
        return;
    };
    let store = Store::connect(&url).await.expect("connect test database");
    let tenant = TenantId::new(Uuid::new_v4());
    let owner_email = format!("owner-{}@example.invalid", Uuid::new_v4());
    let invitee_email = format!("invitee-{}@example.invalid", Uuid::new_v4());
    let issuer = "https://idp.example.invalid";
    let owner_subject = format!("owner-{}", Uuid::new_v4());
    let invitee_subject = format!("invitee-{}", Uuid::new_v4());

    let mut tx = store.begin_tenant(tenant).await.expect("begin tenant");
    tenants::create(&mut tx, &format!("workspace-{}", tenant), "Workspace Test")
        .await
        .expect("create tenant");
    let space = spaces::create(&mut tx, "General")
        .await
        .expect("create space");
    let other_space = spaces::create(&mut tx, "Other")
        .await
        .expect("create second space");
    let session = sessions::create(
        &mut tx,
        sessions::NewSession {
            space_id: space.id,
            project_id: None,
            title: "History",
            temporary: false,
            group_chat: false,
            created_by_user_id: None,
        },
    )
    .await
    .expect("create session");
    let collection = collections::create(
        &mut tx,
        collections::NewCollection {
            space_id: space.id,
            project_id: None,
            name: "Old Collection",
        },
    )
    .await
    .expect("create collection");
    let foreign_collection = collections::create(
        &mut tx,
        collections::NewCollection {
            space_id: other_space.id,
            project_id: None,
            name: "Foreign Collection",
        },
    )
    .await
    .expect("create foreign collection");
    let owner = users::upsert_by_email(&mut tx, &owner_email, "Owner")
        .await
        .expect("create owner");
    let empty: Vec<String> = Vec::new();
    let agent = agents::create(
        &mut tx,
        agents::NewAgent {
            space_id: space.id,
            name: "researcher",
            description: "research helper",
            system_prompt: "be concise",
            model: "mock-model",
            tools: &empty,
            skills: &empty,
            budget: None,
            conversation_starters: &empty,
            knowledge_collection_ids: &[],
            actions: &serde_json::json!([]),
            created_by_user_id: owner.id,
        },
    )
    .await
    .expect("create agent");
    identities::upsert(
        &mut tx,
        owner.id,
        issuer,
        &owner_subject,
        Some(&owner_email),
    )
    .await
    .expect("bind owner");
    memberships::upsert(&mut tx, space.id, owner.id, Role::Owner)
        .await
        .expect("create owner membership");
    tx.commit().await.expect("commit tenant");

    let store_tenant = TenantId::new(Uuid::new_v4());
    let mut store_tx = store
        .begin_tenant(store_tenant)
        .await
        .expect("begin store tenant");
    tenants::create(
        &mut store_tx,
        &format!("store-{}", store_tenant),
        "Store Workspace",
    )
    .await
    .expect("create store tenant");
    let store_space = spaces::create(&mut store_tx, "Store General")
        .await
        .expect("create store space");
    store_tx.commit().await.expect("commit store tenant");

    for (index, text) in ["first", "second", "third"].into_iter().enumerate() {
        let mut message_tx = store
            .begin_tenant(tenant)
            .await
            .expect("begin message transaction");
        let parts = vec![Part::Text {
            text: text.to_owned(),
        }];
        messages::insert(
            &mut message_tx,
            messages::NewMessage {
                session_id: session.id,
                role: if index % 2 == 0 {
                    lanting_types::Role::User
                } else {
                    lanting_types::Role::Assistant
                },
                parts: &parts,
                run_id: None,
            },
        )
        .await
        .expect("insert message");
        message_tx.commit().await.expect("commit message");
        tokio::time::sleep(Duration::from_millis(2)).await;
    }

    let one_time_run = chrono::Utc::now() + chrono::Duration::hours(1);
    let mut task_tx = store
        .begin_tenant(tenant)
        .await
        .expect("begin task transaction");
    let task = tasks::create(
        &mut task_tx,
        tasks::NewTask {
            space_id: space.id,
            project_id: None,
            session_id: Some(session.id),
            user_id: Some(owner.id),
            name: "One-time task",
            prompt: "Run once",
            model: Some("mock-model"),
            schedule: schedule::ScheduleSpec {
                kind: schedule::ScheduleKind::Once,
                timezone: "UTC".to_owned(),
                interval_minutes: None,
                run_time: None,
                weekdays: Vec::new(),
                day_of_month: None,
                run_at: Some(one_time_run),
            },
            enabled: true,
        },
    )
    .await
    .expect("create one-time task");
    task_tx.commit().await.expect("commit task");
    let mut claim_tx = store
        .begin_tenant(tenant)
        .await
        .expect("begin claim transaction");
    let claimed = tasks::claim_due(
        &mut claim_tx,
        one_time_run + chrono::Duration::minutes(1),
        10,
    )
    .await
    .expect("claim one-time task");
    assert!(
        claimed
            .iter()
            .any(|item| item.id == task.id && !item.enabled)
    );
    claim_tx.commit().await.expect("commit claim");

    let other_tenant = TenantId::new(Uuid::new_v4());
    let mut other_tx = store
        .begin_tenant(other_tenant)
        .await
        .expect("begin other tenant");
    tenants::create(
        &mut other_tx,
        &format!("other-workspace-{}", other_tenant),
        "Other Workspace",
    )
    .await
    .expect("create other tenant");
    let foreign_space = spaces::create(&mut other_tx, "Foreign")
        .await
        .expect("create foreign space");
    let foreign_user = users::upsert_by_email(
        &mut other_tx,
        &format!("foreign-{}@example.invalid", Uuid::new_v4()),
        "Foreign",
    )
    .await
    .expect("create foreign user");
    other_tx.commit().await.expect("commit other tenant");

    let owner_identity = AuthenticatedIdentity {
        tenant_id: tenant,
        user_id: UserId::new(Uuid::new_v4()),
        issuer: issuer.to_owned(),
        subject: owner_subject,
        email: Some(owner_email),
        display_name: Some("Owner".to_owned()),
        is_dev: false,
    };
    let resolver = PgPrincipalResolver::new(store.clone());
    let principal = resolver
        .resolve(&owner_identity, None)
        .await
        .expect("resolve owner membership");
    assert_eq!(principal.user_id, owner.id);
    assert_eq!(principal.space_id, space.id);
    assert_eq!(principal.role, Role::Owner);

    let mut memory_tx = store
        .begin_tenant(tenant)
        .await
        .expect("begin memory transaction");
    let extracted_memory = memories::create_extracted(
        &mut memory_tx,
        space.id,
        Some(owner.id),
        Some(session.id),
        None,
        "Owner prefers concise answers",
        None,
    )
    .await
    .expect("save sourced memory")
    .expect("new sourced memory");
    assert_eq!(extracted_memory.source_session_id, Some(session.id));
    memory_tx.commit().await.expect("commit sourced memory");

    let backend = PgBackend::new(store);
    let me = backend.me(&owner_identity).await.expect("load me");
    assert_eq!(me.user_id, owner.id);
    assert_eq!(me.memberships.len(), 1);
    assert_eq!(me.preferences, json!({}));
    let listed_memories = backend
        .list_memories(tenant, space.id, owner.id)
        .await
        .expect("list memories with sources");
    assert!(listed_memories.iter().any(|memory| {
        memory.content == "Owner prefers concise answers"
            && memory.source_session_id == Some(session.id)
    }));

    let held = backend
        .update_space_settings(
            tenant,
            space.id,
            None,
            None,
            None,
            Some(true),
            Some("Case 2026-42"),
        )
        .await
        .expect("enable legal hold");
    assert!(held.legal_hold);
    assert_eq!(held.legal_hold_reason, "Case 2026-42");
    let blocked = backend
        .delete_session(tenant, session.id)
        .await
        .expect_err("legal hold blocks session deletion");
    assert!(blocked.is_conflict());
    let compliance = backend
        .search_compliance(
            tenant,
            space.id,
            ComplianceSearchFilter {
                query: Some("first".to_owned()),
                limit: 100,
                ..ComplianceSearchFilter::default()
            },
        )
        .await
        .expect("search compliance");
    assert!(compliance.legal_hold);
    assert_eq!(compliance.total_results, 1);
    assert_eq!(compliance.conversations[0].messages.len(), 3);
    let released = backend
        .update_space_settings(tenant, space.id, None, None, None, Some(false), None)
        .await
        .expect("release legal hold");
    assert!(!released.legal_hold);
    assert_eq!(released.legal_hold_reason, "");
    let limited = backend
        .update_space_settings(tenant, space.id, None, None, Some(Some(25)), None, None)
        .await
        .expect("set per-space run quota");
    assert_eq!(limited.run_quota_per_day, Some(25));
    let inherited = backend
        .update_space_settings(tenant, space.id, None, None, Some(None), None, None)
        .await
        .expect("clear per-space run quota");
    assert_eq!(inherited.run_quota_per_day, None);

    let scim_pat = backend
        .create_pat(
            tenant,
            space.id,
            owner.id,
            Role::Owner,
            "directory sync",
            vec!["scim".to_owned()],
        )
        .await
        .expect("create SCIM PAT");
    let scim_token = scim_pat.token.as_deref().expect("plaintext SCIM PAT");
    assert!(matches!(
        backend
            .authenticate_scim_token(scim_token)
            .await
            .expect("authenticate SCIM PAT"),
        Some(ScimTokenAuth::Authorized(principal)) if principal.user_id == owner.id
    ));
    let provisioned_email = format!("scim-{}@example.invalid", Uuid::new_v4());
    let provisioned = backend
        .create_scim_user(
            tenant,
            space.id,
            Some("employee-42"),
            &provisioned_email,
            "Provisioned User",
            true,
        )
        .await
        .expect("provision SCIM user");
    assert_eq!(provisioned.role, Role::Member);
    assert!(provisioned.active);
    let member_pat = backend
        .create_pat(
            tenant,
            space.id,
            provisioned.user_id,
            Role::Member,
            "member token",
            vec![],
        )
        .await
        .expect("create member PAT");
    let member_token = member_pat.token.as_deref().expect("plaintext member PAT");
    assert!(
        backend
            .authenticate_pat(member_token)
            .await
            .expect("authenticate active member PAT")
            .is_some()
    );
    let deactivated = backend
        .update_scim_user(
            tenant,
            space.id,
            provisioned.user_id,
            ScimUserUpdate {
                active: Some(false),
                ..ScimUserUpdate::default()
            },
        )
        .await
        .expect("deactivate SCIM user");
    assert!(!deactivated.active);
    assert!(
        backend
            .authenticate_pat(member_token)
            .await
            .expect("authenticate deactivated member PAT")
            .is_none()
    );
    let reactivated = backend
        .update_scim_user(
            tenant,
            space.id,
            provisioned.user_id,
            ScimUserUpdate {
                display_name: Some("Ada Provisioned".to_owned()),
                active: Some(true),
                ..ScimUserUpdate::default()
            },
        )
        .await
        .expect("reactivate SCIM user");
    assert!(reactivated.active);
    assert_eq!(reactivated.display_name, "Ada Provisioned");
    assert!(
        backend
            .authenticate_pat(member_token)
            .await
            .expect("authenticate revoked member PAT")
            .is_none(),
        "deactivation must revoke existing PATs permanently"
    );
    let last_owner = backend
        .update_scim_user(
            tenant,
            space.id,
            owner.id,
            ScimUserUpdate {
                active: Some(false),
                ..ScimUserUpdate::default()
            },
        )
        .await
        .expect_err("the last owner cannot be deactivated through SCIM");
    assert!(last_owner.is_conflict());

    let renamed = backend
        .rename_collection(tenant, space.id, collection.id, "Renamed Collection")
        .await
        .expect("rename collection");
    assert_eq!(renamed.name, "Renamed Collection");

    let project = backend
        .create_project(
            tenant,
            space.id,
            NewProjectInput {
                name: "Research".to_owned(),
                instructions: "Cite every source".to_owned(),
                default_model: Some("mock-model".to_owned()),
                visibility: "space".to_owned(),
            },
        )
        .await
        .expect("create project");
    let project_share_hash = format!("project-share-{}", Uuid::new_v4().simple());
    let project_share = backend
        .create_project_share(
            tenant,
            space.id,
            owner.id,
            project.id,
            &project_share_hash,
            None,
        )
        .await
        .expect("create project share");
    let public_project = backend
        .public_project_share(&project_share_hash)
        .await
        .expect("resolve project share")
        .expect("active project share");
    assert_eq!(public_project.name, "Research");
    assert_eq!(public_project.instructions, "Cite every source");
    let imported_project = backend
        .import_project_share(tenant, other_space.id, &project_share_hash)
        .await
        .expect("import project share");
    assert_eq!(imported_project.name, "Research");
    assert_eq!(
        imported_project.default_model.as_deref(),
        Some("mock-model")
    );
    backend
        .revoke_project_share(tenant, space.id, project_share.id)
        .await
        .expect("revoke project share");
    assert!(
        backend
            .public_project_share(&project_share_hash)
            .await
            .expect("resolve revoked project share")
            .is_none()
    );

    let artifact = backend
        .create_artifact(
            tenant,
            space.id,
            session.id,
            owner.id,
            NewArtifactInput {
                title: "Release plan".to_owned(),
                kind: "document".to_owned(),
                language: "markdown".to_owned(),
                content: "# Draft".to_owned(),
                message_id: None,
            },
        )
        .await
        .expect("create artifact");
    backend
        .update_artifact(
            tenant,
            space.id,
            artifact.id,
            ArtifactPatch {
                content: Some("# Revised".to_owned()),
                user_id: Some(owner.id),
                ..ArtifactPatch::default()
            },
        )
        .await
        .expect("update artifact");
    let restored_artifact = backend
        .restore_artifact_version(tenant, space.id, owner.id, artifact.id, 1)
        .await
        .expect("restore artifact version");
    assert_eq!(restored_artifact.version, 3);
    assert_eq!(restored_artifact.content, "# Draft");
    let artifact_share_hash = format!("artifact-share-{}", Uuid::new_v4().simple());
    let artifact_share = backend
        .create_artifact_share(
            tenant,
            space.id,
            owner.id,
            artifact.id,
            &artifact_share_hash,
            None,
        )
        .await
        .expect("create artifact share");
    let public_artifact = backend
        .public_artifact_share(&artifact_share_hash)
        .await
        .expect("resolve artifact share")
        .expect("active artifact share");
    assert_eq!(public_artifact.title, "Release plan");
    assert_eq!(public_artifact.content, "# Draft");
    let imported_artifact = backend
        .import_artifact_share(tenant, other_space.id, owner.id, &artifact_share_hash)
        .await
        .expect("import artifact share");
    assert_eq!(imported_artifact.artifact.title, "Release plan");
    assert_eq!(imported_artifact.artifact.version, 1);
    assert_ne!(imported_artifact.session.id, session.id);
    backend
        .revoke_artifact_share(tenant, space.id, artifact_share.id)
        .await
        .expect("revoke artifact share");
    assert!(
        backend
            .public_artifact_share(&artifact_share_hash)
            .await
            .expect("resolve revoked artifact share")
            .is_none()
    );

    let invalid_attachment = backend
        .update_agent(
            tenant,
            space.id,
            owner.id,
            agent.id,
            AgentPatch {
                knowledge_collection_ids: Some(vec![foreign_collection.id]),
                ..AgentPatch::default()
            },
        )
        .await
        .expect_err("cross-space collection attachment is rejected");
    assert!(invalid_attachment.is_conflict());

    let updated_agent = backend
        .update_agent(
            tenant,
            space.id,
            owner.id,
            agent.id,
            AgentPatch {
                name: Some("analyst".to_owned()),
                description: Some("Data analysis helper".to_owned()),
                model: Some("gpt-4o".to_owned()),
                conversation_starters: Some(vec!["Analyze this dataset".to_owned()]),
                knowledge_collection_ids: Some(vec![collection.id]),
                enabled: Some(false),
                ..AgentPatch::default()
            },
        )
        .await
        .expect("update agent");
    assert_eq!(updated_agent.name, "analyst");
    assert_eq!(updated_agent.description, "Data analysis helper");
    assert_eq!(updated_agent.model, "gpt-4o");
    assert_eq!(updated_agent.version, 2);
    assert_eq!(updated_agent.knowledge_collection_ids, vec![collection.id]);
    assert!(!updated_agent.enabled);
    backend
        .delete_collection(tenant, space.id, collection.id)
        .await
        .expect("delete attached collection");
    let detached = backend
        .list_agents(tenant, space.id, owner.id)
        .await
        .expect("list agents after collection deletion");
    assert!(detached[0].knowledge_collection_ids.is_empty());
    let history = backend
        .list_agent_versions(tenant, space.id, agent.id)
        .await
        .expect("list agent versions");
    assert_eq!(history.len(), 2);
    assert_eq!(history[0].version, 2);
    let restored = backend
        .restore_agent_version(tenant, space.id, owner.id, agent.id, 1)
        .await
        .expect("restore agent version");
    assert_eq!(restored.version, 3);
    assert_eq!(restored.name, "researcher");
    assert_eq!(restored.description, "research helper");
    let share_hash = format!("share-{}", Uuid::new_v4().simple());
    let share = backend
        .create_agent_share(tenant, space.id, owner.id, agent.id, &share_hash, None)
        .await
        .expect("create agent share");
    let public = backend
        .public_agent_share(&share_hash)
        .await
        .expect("resolve agent share")
        .expect("active share");
    assert_eq!(public.name, "researcher");
    assert_eq!(public.description, "research helper");
    let installed = backend
        .install_agent_share(tenant, other_space.id, owner.id, &share_hash)
        .await
        .expect("install agent share");
    assert_eq!(installed.name, "researcher");
    assert_eq!(installed.system_prompt, "be concise");
    backend
        .revoke_agent_share(tenant, space.id, share.id)
        .await
        .expect("revoke agent share");
    assert!(
        backend
            .public_agent_share(&share_hash)
            .await
            .expect("resolve revoked share")
            .is_none()
    );

    let publishable = backend
        .update_agent(
            tenant,
            space.id,
            owner.id,
            agent.id,
            AgentPatch {
                description: Some("published research helper".to_owned()),
                enabled: Some(true),
                ..AgentPatch::default()
            },
        )
        .await
        .expect("re-enable Agent for publishing");
    let tags = vec!["papers".to_owned(), "analysis".to_owned()];
    let listing = backend
        .publish_agent_store_listing(tenant, space.id, owner.id, agent.id, "research", &tags)
        .await
        .expect("publish Agent Store listing");
    assert_eq!(listing.name, "researcher");
    assert_eq!(listing.version, publishable.version);
    assert_eq!(listing.creator_name, "Owner");
    assert!(listing.published);
    assert!(
        backend
            .set_agent_store_favorite(tenant, owner.id, listing.id, true)
            .await
            .expect("favorite Agent Store listing")
    );
    assert_eq!(
        backend
            .list_agent_store(
                tenant,
                space.id,
                owner.id,
                AgentStoreFilter {
                    query: String::new(),
                    category: None,
                    sort: AgentStoreSort::Newest,
                    limit: 20,
                    offset: 0,
                    favorites_only: true,
                },
            )
            .await
            .expect("list favorite listings")
            .len(),
        1
    );
    assert!(
        !backend
            .set_agent_store_favorite(tenant, owner.id, listing.id, false)
            .await
            .expect("unfavorite Agent Store listing")
    );

    let catalog = backend
        .list_agent_store(
            store_tenant,
            store_space.id,
            owner.id,
            AgentStoreFilter {
                query: "papers".to_owned(),
                category: Some("research".to_owned()),
                sort: AgentStoreSort::Popular,
                limit: 20,
                offset: 0,
                favorites_only: false,
            },
        )
        .await
        .expect("search Agent Store");
    assert_eq!(catalog.len(), 1);
    assert_eq!(catalog[0].id, listing.id);
    assert!(!catalog[0].installed);

    let store_install = backend
        .install_agent_store_listing(store_tenant, store_space.id, owner.id, listing.id)
        .await
        .expect("install Agent Store listing");
    assert_eq!(store_install.name, "researcher");
    assert_eq!(store_install.system_prompt, "be concise");
    assert_eq!(
        backend
            .install_agent_store_listing(store_tenant, store_space.id, owner.id, listing.id)
            .await
            .expect("repeat idempotent install")
            .id,
        store_install.id
    );
    let store_session = backend
        .create_session(
            store_tenant,
            store_space.id,
            CreateSessionInput {
                title: "Store run",
                project_id: None,
                temporary: false,
                group_chat: false,
                participant_user_ids: &[],
                created_by_user_id: owner.id,
            },
        )
        .await
        .expect("create store run session");
    backend
        .create_run(
            store_tenant,
            store_space.id,
            store_session.id,
            &[Part::Text {
                text: "hello".to_owned(),
            }],
            RunOptions {
                agent_id: Some(store_install.id),
                actor_user_id: Some(owner.id),
                ..RunOptions::default()
            },
        )
        .await
        .expect("run installed Agent");
    let store_detail = backend
        .get_public_agent_store_listing(store_tenant, store_space.id, owner.id, listing.id)
        .await
        .expect("load installed listing");
    assert!(store_detail.installed);
    assert_eq!(store_detail.install_count, 1);
    assert_eq!(store_detail.run_count, 1);
    let analytics = backend
        .get_agent_store_analytics(tenant, space.id, agent.id, 7)
        .await
        .expect("load Agent Store analytics");
    assert_eq!(analytics.installs_total, 1);
    assert_eq!(analytics.runs_total, 1);
    assert_eq!(analytics.daily.len(), 7);
    assert_eq!(
        analytics.daily.iter().map(|day| day.installs).sum::<i64>(),
        1
    );
    assert_eq!(analytics.daily.iter().map(|day| day.runs).sum::<i64>(), 1);

    let unpublished = backend
        .unpublish_agent_store_listing(tenant, space.id, agent.id)
        .await
        .expect("unpublish Agent Store listing");
    assert!(!unpublished.published);
    assert!(
        backend
            .list_agent_store(
                store_tenant,
                store_space.id,
                owner.id,
                AgentStoreFilter {
                    query: String::new(),
                    category: None,
                    sort: AgentStoreSort::Newest,
                    limit: 20,
                    offset: 0,
                    favorites_only: false,
                },
            )
            .await
            .expect("list empty catalog")
            .is_empty()
    );
    assert!(
        backend
            .get_public_agent_store_listing(store_tenant, store_space.id, owner.id, listing.id)
            .await
            .expect_err("unpublished listing is hidden")
            .is_not_found()
    );

    let object_key = format!(
        "{}/{}/library/{}/{}",
        tenant,
        space.id,
        owner.id,
        Uuid::new_v4()
    );
    let library_file = backend
        .create_user_file(
            tenant,
            space.id,
            owner.id,
            NewUserFileInput {
                name: "notes.txt".to_owned(),
                mime: "text/plain".to_owned(),
                kind: "text".to_owned(),
                byte_size: 12,
                object_key: object_key.clone(),
            },
        )
        .await
        .expect("create personal library file");
    assert_eq!(library_file.name, "notes.txt");
    assert_eq!(
        backend
            .list_user_files(tenant, space.id, owner.id, Some("text"), 50, 0)
            .await
            .expect("list personal library")
            .len(),
        1
    );
    assert_eq!(
        backend
            .delete_user_file(tenant, space.id, owner.id, library_file.id)
            .await
            .expect("delete personal library file")
            .object_key,
        object_key
    );

    let page = backend
        .list_sessions(
            tenant,
            space.id,
            SessionFilter {
                limit: 1,
                offset: 0,
                ..SessionFilter::default()
            },
        )
        .await
        .expect("list session page");
    assert_eq!(page.len(), 1);

    let exported = backend
        .export_session(tenant, space.id, session.id)
        .await
        .expect("export session");
    assert_eq!(exported.messages.len(), 3);

    let updated_me = backend
        .update_me(
            &owner_identity,
            Some("Ada"),
            Some(json!({"default_model": "openai:gpt-4o", "show_archived": true})),
        )
        .await
        .expect("update profile");
    assert_eq!(updated_me.display_name, "Ada");
    assert_eq!(updated_me.preferences["show_archived"], json!(true));

    let conflict = backend
        .update_member_role(tenant, space.id, owner.id, Role::Member)
        .await
        .expect_err("the last owner cannot be demoted");
    assert!(conflict.is_conflict());

    let created = backend
        .create_invitation(tenant, space.id, owner.id, &invitee_email, Role::Member)
        .await
        .expect("create invitation");
    let invitee_identity = AuthenticatedIdentity {
        tenant_id: tenant,
        user_id: UserId::new(Uuid::new_v4()),
        issuer: issuer.to_owned(),
        subject: invitee_subject,
        email: Some(invitee_email),
        display_name: Some("Invitee".to_owned()),
        is_dev: false,
    };
    let accepted = backend
        .accept_invitation(&invitee_identity, &created.token)
        .await
        .expect("accept invitation");
    assert_eq!(accepted.memberships.len(), 1);
    assert_eq!(accepted.memberships[0].role, Role::Member);

    let reused = backend
        .accept_invitation(&invitee_identity, &created.token)
        .await
        .expect_err("an invitation is single use");
    assert!(reused.is_conflict());

    backend
        .record_audit(tenant, space.id, owner.id, "space.update")
        .await
        .expect("record space update");
    backend
        .record_audit(tenant, space.id, owner.id, "invitation.create")
        .await
        .expect("record invitation create");
    backend
        .record_audit(tenant, other_space.id, owner.id, "space.create")
        .await
        .expect("record other space event");
    backend
        .record_audit(
            other_tenant,
            foreign_space.id,
            foreign_user.id,
            "foreign.event",
        )
        .await
        .expect("record foreign tenant event");

    let events = backend
        .list_audit_events(tenant, space.id, 100)
        .await
        .expect("list audit events");
    assert_eq!(events.len(), 2);
    assert_eq!(events[0].action, "invitation.create");
    assert_eq!(events[1].action, "space.update");
    assert!(events.iter().all(|event| event.user_id == Some(owner.id)));

    let limited = backend
        .list_audit_events(tenant, space.id, 1)
        .await
        .expect("list limited audit events");
    assert_eq!(limited.len(), 1);
    assert_eq!(limited[0].action, "invitation.create");

    let other_space_events = backend
        .list_audit_events(tenant, other_space.id, 100)
        .await
        .expect("list other space audit events");
    assert_eq!(other_space_events.len(), 1);
    assert_eq!(other_space_events[0].action, "space.create");

    let foreign_events = backend
        .list_audit_events(other_tenant, foreign_space.id, 100)
        .await
        .expect("list foreign audit events");
    assert_eq!(foreign_events.len(), 1);
    assert_eq!(foreign_events[0].action, "foreign.event");
    assert_eq!(foreign_events[0].user_id, Some(foreign_user.id));

    let recent = backend
        .list_messages(tenant, space.id, session.id, 2)
        .await
        .expect("list recent messages");
    assert_eq!(recent.len(), 2);
    assert_eq!(
        recent[0].parts,
        vec![Part::Text {
            text: "second".to_owned(),
        }]
    );
    assert_eq!(
        recent[1].parts,
        vec![Part::Text {
            text: "third".to_owned(),
        }]
    );

    let wrong_space = backend
        .list_messages(tenant, other_space.id, session.id, 10)
        .await
        .expect_err("a session cannot be read through another space");
    assert!(wrong_space.is_not_found());
}

#[tokio::test]
async fn private_projects_enforce_collaborator_rls() {
    let Some(url) = std::env::var(TEST_DATABASE_URL_ENV)
        .ok()
        .filter(|value| !value.trim().is_empty())
    else {
        println!("skipping: set {TEST_DATABASE_URL_ENV} to run workspace PostgreSQL tests");
        return;
    };
    let Some(app_url) = std::env::var(TEST_APP_DATABASE_URL_ENV)
        .ok()
        .filter(|value| !value.trim().is_empty())
    else {
        println!("skipping: set {TEST_APP_DATABASE_URL_ENV} to run enforced RLS project tests");
        return;
    };
    let store = Store::connect(&url).await.expect("connect test database");
    let tenant = TenantId::new(Uuid::new_v4());
    let mut tx = store.begin_tenant(tenant).await.expect("begin tenant");
    tenants::create(&mut tx, &format!("private-{tenant}"), "Private Projects")
        .await
        .expect("create tenant");
    let space = spaces::create(&mut tx, "General")
        .await
        .expect("create space");
    let owner = users::upsert_by_email(
        &mut tx,
        &format!("owner-{}@example.invalid", Uuid::new_v4()),
        "Owner",
    )
    .await
    .expect("create owner");
    let collaborator = users::upsert_by_email(
        &mut tx,
        &format!("collaborator-{}@example.invalid", Uuid::new_v4()),
        "Collaborator",
    )
    .await
    .expect("create collaborator");
    let outsider = users::upsert_by_email(
        &mut tx,
        &format!("outsider-{}@example.invalid", Uuid::new_v4()),
        "Outsider",
    )
    .await
    .expect("create outsider");
    memberships::upsert(&mut tx, space.id, owner.id, Role::Owner)
        .await
        .expect("owner membership");
    memberships::upsert(&mut tx, space.id, collaborator.id, Role::Member)
        .await
        .expect("collaborator membership");
    memberships::upsert(&mut tx, space.id, outsider.id, Role::Member)
        .await
        .expect("outsider membership");
    tx.commit().await.expect("commit tenant");

    let backend = PgBackend::new(
        Store::connect(&app_url)
            .await
            .expect("connect application test database"),
    );
    let owner_principal = lanting_auth::Principal {
        tenant_id: tenant,
        space_id: space.id,
        user_id: owner.id,
        role: Role::Owner,
    };
    let collaborator_principal = lanting_auth::Principal {
        tenant_id: tenant,
        space_id: space.id,
        user_id: collaborator.id,
        role: Role::Member,
    };
    let outsider_principal = lanting_auth::Principal {
        tenant_id: tenant,
        space_id: space.id,
        user_id: outsider.id,
        role: Role::Member,
    };
    let project = lanting_gateway::state::scope_actor(
        owner_principal,
        backend.create_project(
            tenant,
            space.id,
            NewProjectInput {
                name: "Private research".to_owned(),
                instructions: "Private instructions".to_owned(),
                default_model: Some("mock-model".to_owned()),
                visibility: "private".to_owned(),
            },
        ),
    )
    .await
    .expect("create private project");
    let first_session = lanting_gateway::state::scope_actor(
        owner_principal,
        backend.create_session(
            tenant,
            space.id,
            CreateSessionInput {
                title: "Private chat",
                project_id: Some(project.id),
                temporary: false,
                group_chat: false,
                participant_user_ids: &[],
                created_by_user_id: owner.id,
            },
        ),
    )
    .await
    .expect("create private session");

    let hidden = lanting_gateway::state::scope_actor(
        outsider_principal,
        backend.list_projects(tenant, space.id),
    )
    .await
    .expect("list outsider projects");
    assert!(hidden.is_empty());
    let hidden_sessions = lanting_gateway::state::scope_actor(
        outsider_principal,
        backend.list_sessions(tenant, space.id, SessionFilter::default()),
    )
    .await
    .expect("list outsider sessions");
    assert!(hidden_sessions.is_empty());

    lanting_gateway::state::scope_actor(
        owner_principal,
        backend.set_project_member(tenant, space.id, project.id, collaborator.id, "viewer"),
    )
    .await
    .expect("add viewer");
    let visible = lanting_gateway::state::scope_actor(
        collaborator_principal,
        backend.list_projects(tenant, space.id),
    )
    .await
    .expect("list collaborator projects");
    assert_eq!(visible.len(), 1);
    assert_eq!(visible[0].role, "viewer");
    let visible_sessions = lanting_gateway::state::scope_actor(
        collaborator_principal,
        backend.list_sessions(tenant, space.id, SessionFilter::default()),
    )
    .await
    .expect("list collaborator sessions");
    assert_eq!(visible_sessions.len(), 1);
    assert_eq!(visible_sessions[0].id, first_session.id);
    let denied = lanting_gateway::state::scope_actor(
        collaborator_principal,
        backend.create_session(
            tenant,
            space.id,
            CreateSessionInput {
                title: "Viewer write",
                project_id: Some(project.id),
                temporary: false,
                group_chat: false,
                participant_user_ids: &[],
                created_by_user_id: collaborator.id,
            },
        ),
    )
    .await;
    assert!(denied.is_err(), "viewer must not insert project sessions");

    lanting_gateway::state::scope_actor(
        owner_principal,
        backend.set_project_member(tenant, space.id, project.id, collaborator.id, "editor"),
    )
    .await
    .expect("promote collaborator");
    let created = lanting_gateway::state::scope_actor(
        collaborator_principal,
        backend.create_session(
            tenant,
            space.id,
            CreateSessionInput {
                title: "Editor chat",
                project_id: Some(project.id),
                temporary: false,
                group_chat: false,
                participant_user_ids: &[],
                created_by_user_id: collaborator.id,
            },
        ),
    )
    .await
    .expect("editor creates session");
    assert_eq!(created.project_id, Some(project.id));

    lanting_gateway::state::scope_actor(
        owner_principal,
        backend.remove_project_member(tenant, space.id, project.id, collaborator.id),
    )
    .await
    .expect("remove collaborator");
    let removed = lanting_gateway::state::scope_actor(
        collaborator_principal,
        backend.list_projects(tenant, space.id),
    )
    .await
    .expect("list after removal");
    assert!(removed.is_empty());
}

#[tokio::test]
async fn activity_aggregates_current_user_runs_tasks_and_notifications() {
    let Some(url) = std::env::var(TEST_DATABASE_URL_ENV)
        .ok()
        .filter(|value| !value.trim().is_empty())
    else {
        println!("skipping: set {TEST_DATABASE_URL_ENV} to run workspace PostgreSQL tests");
        return;
    };
    let store = Store::connect(&url).await.expect("connect test database");
    let tenant = TenantId::new(Uuid::new_v4());
    let mut tx = store.begin_tenant(tenant).await.expect("begin tenant");
    tenants::create(&mut tx, &format!("activity-{tenant}"), "Activity Test")
        .await
        .expect("create tenant");
    let space = spaces::create(&mut tx, "General")
        .await
        .expect("create space");
    let user = users::upsert_by_email(
        &mut tx,
        &format!("activity-{}@example.invalid", Uuid::new_v4()),
        "Activity User",
    )
    .await
    .expect("create user");
    let other_user = users::upsert_by_email(
        &mut tx,
        &format!("activity-other-{}@example.invalid", Uuid::new_v4()),
        "Other User",
    )
    .await
    .expect("create other user");
    let session = sessions::create(
        &mut tx,
        sessions::NewSession {
            space_id: space.id,
            project_id: None,
            title: "Activity session",
            temporary: false,
            group_chat: false,
            created_by_user_id: Some(user.id),
        },
    )
    .await
    .expect("create session");

    let active_run = runs::create(
        &mut tx,
        runs::NewRun {
            session_id: session.id,
            parent_run_id: None,
            agent_id: None,
            created_by_user_id: Some(user.id),
            model: "mock-model",
            budget: None,
        },
    )
    .await
    .expect("create active run");
    let finished_run = runs::create(
        &mut tx,
        runs::NewRun {
            session_id: session.id,
            parent_run_id: None,
            agent_id: None,
            created_by_user_id: Some(user.id),
            model: "mock-model",
            budget: None,
        },
    )
    .await
    .expect("create finished run");
    runs::set_status(&mut tx, finished_run.id, RunStatus::Completed, None)
        .await
        .expect("complete run");
    let other_run = runs::create(
        &mut tx,
        runs::NewRun {
            session_id: session.id,
            parent_run_id: None,
            agent_id: None,
            created_by_user_id: Some(other_user.id),
            model: "mock-model",
            budget: None,
        },
    )
    .await
    .expect("create other user's run");

    let task = tasks::create(
        &mut tx,
        tasks::NewTask {
            space_id: space.id,
            project_id: None,
            session_id: Some(session.id),
            user_id: Some(user.id),
            name: "Daily brief",
            prompt: "Summarize updates",
            model: None,
            schedule: schedule::ScheduleSpec {
                kind: schedule::ScheduleKind::Interval,
                timezone: "UTC".to_owned(),
                interval_minutes: Some(60),
                run_time: None,
                weekdays: Vec::new(),
                day_of_month: None,
                run_at: None,
            },
            enabled: true,
        },
    )
    .await
    .expect("create watched task");
    tasks::create(
        &mut tx,
        tasks::NewTask {
            space_id: space.id,
            project_id: None,
            session_id: Some(session.id),
            user_id: Some(user.id),
            name: "Paused task",
            prompt: "Do not show",
            model: None,
            schedule: schedule::ScheduleSpec {
                kind: schedule::ScheduleKind::Interval,
                timezone: "UTC".to_owned(),
                interval_minutes: Some(60),
                run_time: None,
                weekdays: Vec::new(),
                day_of_month: None,
                run_at: None,
            },
            enabled: false,
        },
    )
    .await
    .expect("create paused task");
    let link = format!("session:{}", session.id);
    let notification = notifications::create(
        &mut tx,
        notifications::NewNotification {
            space_id: space.id,
            user_id: user.id,
            kind: "task",
            title: "Task finished",
            body: "Daily brief completed",
            link: Some(link.as_str()),
        },
    )
    .await
    .expect("create notification");
    notifications::create(
        &mut tx,
        notifications::NewNotification {
            space_id: space.id,
            user_id: other_user.id,
            kind: "task",
            title: "Other user's notification",
            body: "Private",
            link: None,
        },
    )
    .await
    .expect("create other user's notification");
    tx.commit().await.expect("commit activity fixture");

    let backend = PgBackend::new(store);
    let activity = backend
        .get_activity(tenant, space.id, user.id, 10)
        .await
        .expect("load activity");
    assert_eq!(activity.working.len(), 1);
    assert_eq!(activity.working[0].run_id, Some(active_run.id));
    assert_eq!(activity.working[0].status, "queued");
    assert_eq!(activity.working[0].title, "Activity session");
    assert_eq!(
        activity.working[0].link,
        Some(format!("session:{}", session.id))
    );
    assert_eq!(activity.done.len(), 1);
    assert_eq!(activity.done[0].run_id, Some(finished_run.id));
    assert_eq!(activity.done[0].status, "completed");
    assert_eq!(activity.watching.len(), 1);
    assert_eq!(activity.watching[0].task_id, Some(task.id));
    assert!(activity.watching[0].due_at.is_some());
    assert_eq!(activity.reminders.len(), 1);
    assert_eq!(activity.reminders[0].id, notification.id.to_string());
    assert_eq!(activity.reminders[0].status, "unread");
    assert!(
        activity
            .working
            .iter()
            .all(|item| item.run_id != Some(other_run.id)),
        "another user's run must not appear"
    );
}

#[tokio::test]
async fn webhook_task_creates_run_with_payload_and_can_be_revoked() {
    let Some(url) = std::env::var(TEST_DATABASE_URL_ENV)
        .ok()
        .filter(|value| !value.trim().is_empty())
    else {
        println!("skipping: set {TEST_DATABASE_URL_ENV} to run workspace PostgreSQL tests");
        return;
    };
    let store = Store::connect(&url).await.expect("connect test database");
    let tenant = TenantId::new(Uuid::new_v4());
    let mut tx = store.begin_tenant(tenant).await.expect("begin tenant");
    tenants::create(&mut tx, &format!("webhook-{tenant}"), "Webhook Test")
        .await
        .expect("create tenant");
    let space = spaces::create(&mut tx, "General")
        .await
        .expect("create space");
    let user = users::upsert_by_email(
        &mut tx,
        &format!("webhook-{}@example.invalid", Uuid::new_v4()),
        "Webhook User",
    )
    .await
    .expect("create user");
    tx.commit().await.expect("commit tenant");

    let backend = PgBackend::new(store.clone());
    let task = backend
        .create_task(
            tenant,
            space.id,
            user.id,
            NewTaskInput {
                name: "Deploy watcher".to_owned(),
                prompt: "Summarize the deployment event".to_owned(),
                model: Some("mock-model".to_owned()),
                project_id: None,
                session_id: None,
                schedule_kind: "webhook".to_owned(),
                interval_minutes: None,
                timezone: "UTC".to_owned(),
                run_time: None,
                weekdays: Vec::new(),
                day_of_month: None,
                run_at: None,
                enabled: true,
            },
        )
        .await
        .expect("create webhook task");
    assert!(task.next_run_at.is_none());
    assert!(!task.webhook_configured);

    let token_hash = format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple());
    let webhook = backend
        .create_task_webhook(tenant, space.id, task.id, user.id, &token_hash)
        .await
        .expect("create task webhook");
    assert!(webhook.configured);
    assert!(webhook.created_at.is_some());

    let triggered = backend
        .trigger_task_webhook(
            &token_hash,
            &json!({"event": "deploy", "ok": true, "build": 42}),
        )
        .await
        .expect("trigger webhook");
    assert!(triggered);

    let mut tx = store.begin_tenant(tenant).await.expect("begin inspect tx");
    let stored_task = tasks::list(&mut tx, space.id)
        .await
        .expect("list tasks")
        .into_iter()
        .find(|row| row.id == task.id)
        .expect("stored task");
    assert!(stored_task.enabled);
    assert!(stored_task.next_run_at.is_none());
    let run_id = stored_task.last_run_id.expect("task run id");
    let run = runs::get(&mut tx, run_id).await.expect("load run");
    assert_eq!(run.created_by_user_id, Some(user.id));
    assert_eq!(run.model, "mock-model");
    let messages = messages::list_recent_by_session(&mut tx, run.session_id, 10)
        .await
        .expect("list messages");
    let text = messages
        .iter()
        .flat_map(|message| message.parts.iter())
        .filter_map(|part| match part {
            Part::Text { text } => Some(text.as_str()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("\n");
    assert!(text.contains("Summarize the deployment event"));
    assert!(text.contains("\"event\": \"deploy\""));
    assert!(text.contains("\"build\": 42"));
    let notifications = notifications::list_for_user(&mut tx, space.id, user.id, 10)
        .await
        .expect("list notifications");
    assert_eq!(notifications[0].title, "Webhook 任务已运行");
    let active = task_webhooks::get_active(&mut tx, space.id, task.id)
        .await
        .expect("load active webhook")
        .expect("active webhook");
    assert!(active.last_triggered_at.is_some());
    let audit_events = audit::list(&mut tx, space.id, 20)
        .await
        .expect("list audit");
    assert!(
        audit_events
            .iter()
            .any(|event| event.action == "task.webhook.trigger")
    );
    tx.commit().await.expect("commit inspect tx");

    backend
        .trigger_task(tenant, space.id, task.id)
        .await
        .expect("mark task run-now");
    let mut tx = store.begin_tenant(tenant).await.expect("begin claim tx");
    let due = tasks::claim_due(
        &mut tx,
        chrono::Utc::now() + chrono::Duration::seconds(1),
        10,
    )
    .await
    .expect("claim due webhook task");
    assert_eq!(due.len(), 1);
    assert!(due[0].enabled);
    assert!(due[0].next_run_at.is_none());
    tx.commit().await.expect("commit claim tx");

    let revoked = backend
        .revoke_task_webhook(tenant, space.id, task.id, user.id)
        .await
        .expect("revoke webhook");
    assert!(!revoked.configured);
    assert!(
        !backend
            .trigger_task_webhook(&token_hash, &json!({}))
            .await
            .expect("trigger revoked webhook")
    );
}

#[tokio::test]
async fn workspace_search_aggregates_chats_projects_pages_files_and_knowledge() {
    let Some(url) = std::env::var(TEST_DATABASE_URL_ENV)
        .ok()
        .filter(|value| !value.trim().is_empty())
    else {
        println!("skipping: set {TEST_DATABASE_URL_ENV} to run workspace PostgreSQL tests");
        return;
    };
    let store = Store::connect(&url).await.expect("connect test database");
    let tenant = TenantId::new(Uuid::new_v4());
    let mut tx = store.begin_tenant(tenant).await.expect("begin tenant");
    tenants::create(&mut tx, &format!("search-{tenant}"), "Search Test")
        .await
        .expect("create tenant");
    let space = spaces::create(&mut tx, "General")
        .await
        .expect("create space");
    let user = users::upsert_by_email(
        &mut tx,
        &format!("search-{}@example.invalid", Uuid::new_v4()),
        "Search User",
    )
    .await
    .expect("create user");
    let session = sessions::create(
        &mut tx,
        sessions::NewSession {
            space_id: space.id,
            project_id: None,
            title: "Release notes",
            temporary: false,
            group_chat: false,
            created_by_user_id: Some(user.id),
        },
    )
    .await
    .expect("create session");
    let parts = vec![Part::Text {
        text: "the needle appears in this message".to_owned(),
    }];
    messages::insert(
        &mut tx,
        messages::NewMessage {
            session_id: session.id,
            role: lanting_types::Role::User,
            parts: &parts,
            run_id: None,
        },
    )
    .await
    .expect("insert message");
    let project = projects::create(
        &mut tx,
        projects::NewProject {
            space_id: space.id,
            name: "Needle project",
            instructions: "Track release work",
            default_model: None,
            visibility: "space",
            created_by_user_id: Some(user.id),
        },
    )
    .await
    .expect("create project");
    let artifact = artifacts::create(
        &mut tx,
        artifacts::NewArtifact {
            space_id: space.id,
            session_id: session.id,
            run_id: None,
            message_id: None,
            user_id: Some(user.id),
            title: "Release plan",
            kind: "document",
            language: "markdown",
            content: "needle in page",
        },
    )
    .await
    .expect("create artifact");
    let object_key = format!("search/{}/needle.txt", Uuid::new_v4());
    let file = user_files::create(
        &mut tx,
        user_files::NewUserFile {
            space_id: space.id,
            user_id: user.id,
            name: "needle.txt",
            mime: "text/plain",
            kind: "text",
            byte_size: 12,
            object_key: &object_key,
        },
    )
    .await
    .expect("create user file");
    let collection = collections::create(
        &mut tx,
        collections::NewCollection {
            space_id: space.id,
            project_id: Some(project.id),
            name: "Search collection",
        },
    )
    .await
    .expect("create collection");
    let document = documents::create(
        &mut tx,
        documents::NewDocument {
            space_id: space.id,
            collection_id: Some(collection.id),
            name: "Needle guide",
            mime: "text/plain",
            content: "needle source",
            object_key: None,
            byte_size: 0,
        },
    )
    .await
    .expect("create document");
    documents::set_status(&mut tx, document.id, DocumentStatus::Ready, None)
        .await
        .expect("mark document ready");
    chunks::insert_many(
        &mut tx,
        document.id,
        &[chunks::NewChunk {
            chunk_index: 0,
            content: "the needle chunk",
            page: Some(1),
            char_offset: 0,
            embedding: None,
        }],
    )
    .await
    .expect("insert chunk");
    tx.commit().await.expect("commit search fixture");

    let backend = PgBackend::new(store);
    let results = backend
        .search_workspace(tenant, space.id, user.id, "needle", 5)
        .await
        .expect("search workspace");
    assert_eq!(results.query, "needle");
    assert_eq!(results.sessions.len(), 1);
    assert_eq!(results.sessions[0].id, session.id);
    assert_eq!(results.projects.len(), 1);
    assert_eq!(results.projects[0].id, project.id);
    assert_eq!(results.artifacts.len(), 1);
    assert_eq!(results.artifacts[0].id, artifact.id);
    assert_eq!(results.files.len(), 1);
    assert_eq!(results.files[0].id, file.id);
    assert_eq!(results.documents.len(), 1);
    assert_eq!(results.documents[0].id, document.id);
    assert_eq!(results.knowledge.len(), 1);
    assert_eq!(results.knowledge[0].document_name, "Needle guide");
    assert_eq!(results.knowledge[0].content, "the needle chunk");
}

#[tokio::test]
async fn task_share_imports_scheduled_and_webhook_templates_into_another_space() {
    let Some(url) = std::env::var(TEST_DATABASE_URL_ENV)
        .ok()
        .filter(|value| !value.trim().is_empty())
    else {
        println!("skipping: set {TEST_DATABASE_URL_ENV} to run workspace PostgreSQL tests");
        return;
    };
    let store = Store::connect(&url).await.expect("connect test database");
    let tenant = TenantId::new(Uuid::new_v4());
    let mut tx = store.begin_tenant(tenant).await.expect("begin tenant");
    tenants::create(&mut tx, &format!("task-share-{tenant}"), "Task Share Test")
        .await
        .expect("create tenant");
    let source_space = spaces::create(&mut tx, "Source")
        .await
        .expect("create source space");
    let target_space = spaces::create(&mut tx, "Target")
        .await
        .expect("create target space");
    let user = users::upsert_by_email(
        &mut tx,
        &format!("task-share-{}@example.invalid", Uuid::new_v4()),
        "Task Share User",
    )
    .await
    .expect("create user");
    tx.commit().await.expect("commit tenant");

    let backend = PgBackend::new(store.clone());
    let scheduled = backend
        .create_task(
            tenant,
            source_space.id,
            user.id,
            NewTaskInput {
                name: "Shared brief".to_owned(),
                prompt: "Summarize the workspace".to_owned(),
                model: Some("mock-model".to_owned()),
                project_id: None,
                session_id: None,
                schedule_kind: "interval".to_owned(),
                interval_minutes: Some(60),
                timezone: "UTC".to_owned(),
                run_time: None,
                weekdays: Vec::new(),
                day_of_month: None,
                run_at: None,
                enabled: true,
            },
        )
        .await
        .expect("create scheduled task");
    let scheduled_hash = format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple());
    let scheduled_share = backend
        .create_task_share(
            tenant,
            source_space.id,
            user.id,
            scheduled.id,
            &scheduled_hash,
            None,
        )
        .await
        .expect("share scheduled task");
    let public = backend
        .public_task_share(&scheduled_hash)
        .await
        .expect("load public task share")
        .expect("public task share");
    assert_eq!(public.name, "Shared brief");
    assert_eq!(public.schedule_kind, "interval");
    assert_eq!(public.interval_minutes, Some(60));

    let imported = backend
        .import_task_share(tenant, target_space.id, user.id, &scheduled_hash)
        .await
        .expect("import scheduled task");
    assert_ne!(imported.id, scheduled.id);
    assert_eq!(imported.name, "Shared brief");
    assert_eq!(imported.schedule_kind, "interval");
    assert!(imported.next_run_at.is_some());
    assert!(!imported.webhook_configured);
    let mut tx = store
        .begin_tenant(tenant)
        .await
        .expect("begin target check");
    let imported_row = tasks::get(&mut tx, imported.id)
        .await
        .expect("load imported task");
    assert_eq!(imported_row.space_id, target_space.id);
    tx.commit().await.expect("commit target check");

    let webhook_task = backend
        .create_task(
            tenant,
            source_space.id,
            user.id,
            NewTaskInput {
                name: "Shared webhook".to_owned(),
                prompt: "Handle the event".to_owned(),
                model: None,
                project_id: None,
                session_id: None,
                schedule_kind: "webhook".to_owned(),
                interval_minutes: None,
                timezone: "UTC".to_owned(),
                run_time: None,
                weekdays: Vec::new(),
                day_of_month: None,
                run_at: None,
                enabled: true,
            },
        )
        .await
        .expect("create webhook task");
    let webhook_hash = format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple());
    backend
        .create_task_share(
            tenant,
            source_space.id,
            user.id,
            webhook_task.id,
            &webhook_hash,
            None,
        )
        .await
        .expect("share webhook task");
    let imported_webhook = backend
        .import_task_share(tenant, target_space.id, user.id, &webhook_hash)
        .await
        .expect("import webhook task");
    assert_eq!(imported_webhook.schedule_kind, "webhook");
    assert!(imported_webhook.next_run_at.is_none());
    assert!(!imported_webhook.webhook_configured);

    let revoked = backend
        .revoke_task_share(tenant, source_space.id, scheduled_share.id)
        .await
        .expect("revoke task share");
    assert!(revoked.revoked_at.is_some());
    assert!(
        backend
            .public_task_share(&scheduled_hash)
            .await
            .expect("load revoked public share")
            .is_none()
    );
    assert!(
        backend
            .import_task_share(tenant, target_space.id, user.id, &scheduled_hash)
            .await
            .is_err()
    );
}

#[tokio::test]
async fn site_publishes_updates_remixes_and_unpublishes_an_artifact() {
    let Some(url) = std::env::var(TEST_DATABASE_URL_ENV)
        .ok()
        .filter(|value| !value.trim().is_empty())
    else {
        println!("skipping: set {TEST_DATABASE_URL_ENV} to run workspace PostgreSQL tests");
        return;
    };
    let store = Store::connect(&url).await.expect("connect test database");
    let tenant = TenantId::new(Uuid::new_v4());
    let mut tx = store.begin_tenant(tenant).await.expect("begin tenant");
    tenants::create(&mut tx, &format!("site-{tenant}"), "Site Test")
        .await
        .expect("create tenant");
    let space = spaces::create(&mut tx, "General")
        .await
        .expect("create space");
    let user = users::upsert_by_email(
        &mut tx,
        &format!("site-{}@example.invalid", Uuid::new_v4()),
        "Site User",
    )
    .await
    .expect("create user");
    tx.commit().await.expect("commit tenant");

    let backend = PgBackend::new(store);
    let session = backend
        .create_session(
            tenant,
            space.id,
            CreateSessionInput {
                title: "Site source",
                project_id: None,
                temporary: false,
                group_chat: false,
                participant_user_ids: &[],
                created_by_user_id: user.id,
            },
        )
        .await
        .expect("create session");
    let artifact = backend
        .create_artifact(
            tenant,
            space.id,
            session.id,
            user.id,
            NewArtifactInput {
                title: "Landing".to_owned(),
                kind: "code".to_owned(),
                language: "html".to_owned(),
                content: "<h1>Hello</h1>".to_owned(),
                message_id: None,
            },
        )
        .await
        .expect("create artifact");
    let slug = Uuid::new_v4().simple().to_string();
    let site = backend
        .publish_site(
            tenant,
            space.id,
            user.id,
            PublishSiteInput {
                artifact_id: artifact.id,
                slug: &slug,
                title: Some("My site"),
                description: Some("Landing page"),
            },
        )
        .await
        .expect("publish site");
    assert_eq!(site.slug, slug);
    assert_eq!(site.title, "My site");
    assert_eq!(site.artifact_version, 1);
    assert_eq!(site.path, format!("/sites/{slug}"));
    assert!(
        backend
            .get_artifact_site(tenant, space.id, artifact.id)
            .await
            .expect("load artifact site")
            .is_some()
    );
    let public = backend
        .public_site(&slug)
        .await
        .expect("load public site")
        .expect("public site");
    assert_eq!(public.content, "<h1>Hello</h1>");
    assert_eq!(backend.list_sites(tenant, space.id).await.unwrap().len(), 1);

    backend
        .update_artifact(
            tenant,
            space.id,
            artifact.id,
            ArtifactPatch {
                title: None,
                language: None,
                content: Some("<h1>Updated</h1>".to_owned()),
                user_id: Some(user.id),
            },
        )
        .await
        .expect("update artifact");
    let updated = backend
        .publish_site(
            tenant,
            space.id,
            user.id,
            PublishSiteInput {
                artifact_id: artifact.id,
                slug: &slug,
                title: None,
                description: None,
            },
        )
        .await
        .expect("republish site");
    assert_eq!(updated.slug, slug);
    assert_eq!(updated.title, "My site");
    assert_eq!(updated.description, "Landing page");
    assert_eq!(updated.artifact_version, 2);
    assert_eq!(
        backend.public_site(&slug).await.unwrap().unwrap().content,
        "<h1>Updated</h1>"
    );

    let remixed = backend
        .remix_site(tenant, space.id, user.id, &slug)
        .await
        .expect("remix site");
    assert_ne!(remixed.artifact.id, artifact.id);
    assert_eq!(remixed.artifact.content, "<h1>Updated</h1>");
    assert_eq!(remixed.session.title, "My site");

    let profile_slug = format!("profile-{}", &Uuid::new_v4().simple().to_string()[..8]);
    let profile = backend
        .update_my_public_profile(tenant, user.id, &profile_slug, "Public bio", true)
        .await
        .expect("save public profile");
    assert_eq!(profile.slug.as_deref(), Some(profile_slug.as_str()));
    assert_eq!(profile.available_sites.len(), 1);
    let profile = backend
        .add_my_public_profile_site(tenant, user.id, site.id)
        .await
        .expect("showcase site");
    assert_eq!(profile.sites.len(), 1);
    let public_profile = backend
        .public_profile(&profile_slug)
        .await
        .expect("load public profile")
        .expect("public profile");
    assert_eq!(public_profile.display_name, "Site User");
    assert_eq!(public_profile.bio, "Public bio");
    assert_eq!(public_profile.sites.len(), 1);
    assert_eq!(public_profile.sites[0].title, "My site");

    backend
        .unpublish_site(tenant, space.id, artifact.id)
        .await
        .expect("unpublish site");
    assert!(
        backend
            .public_site(&slug)
            .await
            .expect("load unpublished site")
            .is_none()
    );
    let public_profile = backend
        .public_profile(&profile_slug)
        .await
        .expect("load public profile after site removal")
        .expect("public profile");
    assert!(public_profile.sites.is_empty());
    backend
        .update_my_public_profile(tenant, user.id, &profile_slug, "Public bio", false)
        .await
        .expect("hide public profile");
    assert!(
        backend
            .public_profile(&profile_slug)
            .await
            .expect("load hidden profile")
            .is_none()
    );
    assert!(
        backend
            .get_artifact_site(tenant, space.id, artifact.id)
            .await
            .expect("load artifact site after unpublish")
            .is_none()
    );
}

#[tokio::test]
async fn service_accounts_authenticate_and_revoke_tokens_in_postgres() {
    let Some(url) = std::env::var(TEST_DATABASE_URL_ENV)
        .ok()
        .filter(|value| !value.trim().is_empty())
    else {
        println!("skipping: set {TEST_DATABASE_URL_ENV} to run workspace PostgreSQL tests");
        return;
    };
    let store = Store::connect(&url).await.expect("connect test database");
    let tenant = TenantId::new(Uuid::new_v4());
    let mut tx = store.begin_tenant(tenant).await.expect("begin tenant");
    tenants::create(&mut tx, &format!("service-{tenant}"), "Service Test")
        .await
        .expect("create tenant");
    let space = spaces::create(&mut tx, "General")
        .await
        .expect("create space");
    let owner =
        users::upsert_by_email(&mut tx, &format!("owner-{tenant}@example.invalid"), "Owner")
            .await
            .expect("create owner");
    memberships::upsert(&mut tx, space.id, owner.id, Role::Owner)
        .await
        .expect("grant owner");
    tx.commit().await.expect("commit seed");

    let backend = PgBackend::new(store.clone());
    let account = backend
        .create_service_account(
            tenant,
            space.id,
            owner.id,
            "release-automation",
            Role::Admin,
        )
        .await
        .expect("create service account");
    assert_eq!(account.name, "release-automation");
    assert_eq!(account.role, Role::Admin);
    assert!(account.enabled);

    let mut tx = store
        .begin_tenant(tenant)
        .await
        .expect("begin account read");
    let stored = service_accounts::get(&mut tx, account.id)
        .await
        .expect("load stored service account");
    tx.commit().await.expect("commit account read");
    assert_ne!(stored.user_id, owner.id);

    let created_token = backend
        .create_service_account_token(
            tenant,
            space.id,
            owner.id,
            account.id,
            "production-runner",
            vec!["codex".to_owned()],
            chrono::Utc::now() + chrono::Duration::hours(1),
        )
        .await
        .expect("create service account token");
    let token = created_token.token.clone().expect("plaintext token");
    assert!(token.starts_with("lanting_sa_"));

    let auth = AuthState::new(AuthConfig::from_env())
        .with_access_token_resolver(Arc::new(PgAccessTokenResolver::new(store.clone())));
    let principal = auth
        .authenticate(Some(&format!("Bearer {token}")))
        .await
        .expect("authenticate service account token");
    assert_eq!(principal.tenant_id, tenant);
    assert_eq!(principal.space_id, space.id);
    assert_eq!(principal.user_id, stored.user_id);
    assert_eq!(principal.role, Role::Admin);

    let listed = backend
        .list_service_account_tokens(tenant, space.id, account.id)
        .await
        .expect("list service account tokens");
    assert_eq!(listed.len(), 1);
    assert!(listed[0].token.is_none());

    backend
        .revoke_service_account_token(tenant, space.id, account.id, created_token.id)
        .await
        .expect("revoke service account token");
    assert_eq!(
        auth.authenticate(Some(&format!("Bearer {token}")))
            .await
            .unwrap_err(),
        lanting_auth::AuthError::InvalidToken
    );

    let second = backend
        .create_service_account_token(
            tenant,
            space.id,
            owner.id,
            account.id,
            "rotated-runner",
            vec!["codex".to_owned()],
            chrono::Utc::now() + chrono::Duration::hours(1),
        )
        .await
        .expect("create second token")
        .token
        .expect("second plaintext token");
    backend
        .set_service_account_enabled(tenant, account.id, false)
        .await
        .expect("disable service account");
    assert_eq!(
        auth.authenticate(Some(&format!("Bearer {second}")))
            .await
            .unwrap_err(),
        lanting_auth::AuthError::InvalidToken
    );
    let tokens = backend
        .list_service_account_tokens(tenant, space.id, account.id)
        .await
        .expect("list revoked tokens");
    assert_eq!(tokens.len(), 2);
    assert!(tokens.iter().all(|token| token.revoked_at.is_some()));

    backend
        .set_service_account_enabled(tenant, account.id, true)
        .await
        .expect("enable service account");
    let third = backend
        .create_service_account_token(
            tenant,
            space.id,
            owner.id,
            account.id,
            "final-runner",
            vec!["codex".to_owned()],
            chrono::Utc::now() + chrono::Duration::hours(1),
        )
        .await
        .expect("create third token")
        .token
        .expect("third plaintext token");
    backend
        .delete_service_account(tenant, account.id)
        .await
        .expect("delete service account");
    assert_eq!(
        auth.authenticate(Some(&format!("Bearer {third}")))
            .await
            .unwrap_err(),
        lanting_auth::AuthError::InvalidToken
    );
    let mut tx = store.begin_tenant(tenant).await.expect("begin delete read");
    assert!(
        service_accounts::get(&mut tx, account.id)
            .await
            .expect_err("deleted service account")
            .is_not_found()
    );
    assert!(
        users::get(&mut tx, stored.user_id)
            .await
            .expect_err("deleted shadow user")
            .is_not_found()
    );
    tx.commit().await.expect("commit delete read");
}
