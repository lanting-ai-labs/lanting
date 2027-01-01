//! Entry point of the lanting worker.
//!
//! The worker runs two independent loops over its configured tenant allowlist:
//!
//! * the **run loop** claims queued runs, executes them through
//!   [`RunExecutor`] and backs off for 500 ms whenever the queue is empty;
//! * the **ingestion loop** claims `pending` documents, chunks and embeds them
//!   through `lanting_knowledge::ingest_document` and flips them to `ready`
//!   (or `failed` with the error recorded), backing off the same way.
//!
//! The two loops are separate tasks sharing one shutdown flag: Ctrl-C finishes
//! the run and the document in flight and then stops both loops.

use std::collections::{HashMap, HashSet};
use std::process::ExitCode;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use base64::Engine as _;
use futures_util::StreamExt;
use futures_util::future::join_all;
use hmac::{Hmac, Mac};
use lanting_agent::{
    CancelRegistry, EventPublisher, HookContext, HookEvent, HookExecutor, HookResult,
    MemoryPublisher, ModelProviderResolver, ProjectDoc, ProjectDocContext, ProjectDocProvider,
    Quota, RedisPublisher, RunExecutor,
};
use lanting_auth::AuthConfig;
use lanting_config::Config;
use lanting_knowledge::{IngestOptions, S3Store, extract_text, ingest_document};
use lanting_mcp::oauth::{self, AuthorizationServerMetadata, StoredOAuth, TokenResponse};
use lanting_mcp::{CompositeTools, HttpMcpClient, McpClient, McpToolset, StdioMcpClient};
use lanting_model_resolver::ModelResolver;
use lanting_provider::{
    ChatMessage, ChatRequest, EditImageRequest, EmbedRequest, ImageEditInput, ImageRequest,
    MockProvider, ModelProvider, ModelRole, RemixVideoRequest, ScriptedTurn, StreamEvent, ToolSpec,
    VideoRequest,
};
use lanting_skills::{Skill, SkillMetadata, SkillRegistry};
use lanting_store::crypto::Cipher;
use lanting_store::{
    AgentId, AuditWebhookDeliveryRow, ComputerId, ComputerState, DocumentWithContent, McpServerId,
    RunRow, Store,
    agent_actions::{self, StoredAgentAction},
    agents, audit_webhooks, computers, documents, github_connections, goals, hooks, integrations,
    media, memories, messages, model_configs, notifications, projects, provisioning, runs,
    sessions, tasks,
};
use lanting_tools::{
    ApprovalPolicy, FilePublishTool, HttpActionTool, Tool, ToolApproval, ToolContext, ToolError,
    ToolExecutor, ToolOutput, ToolRegistry,
    command_rules::{CommandRuleDecision, CommandRuleSet},
};
use lanting_types::{Part, Role, RunId, RunStatus, SpaceId, TenantId, UserId};
use regex::Regex;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use tokio::sync::RwLock;
use tracing_subscriber::EnvFilter;

/// How long the worker idles when the queue is empty.
const IDLE_BACKOFF: Duration = Duration::from_millis(500);
const MEMORY_REEMBED_BACKOFF: Duration = Duration::from_secs(5);

const ENV_COMPUTERD_HTTP_URL: &str = "LANTING_COMPUTERD_HTTP_URL";
const DEFAULT_COMPUTERD_HTTP_URL: &str = "http://127.0.0.1:7777";
const ENV_LOCAL_COMPUTER_ENABLED: &str = "LANTING_LOCAL_COMPUTER_ENABLED";
const LOCAL_COMPUTER_ID: &str = "00000000-0000-0000-0000-6c6f63616c63";
const ENV_PROJECT_DOC_FALLBACK_FILENAMES: &str = "LANTING_PROJECT_DOC_FALLBACK_FILENAMES";
const ENV_PROJECT_DOC_MAX_BYTES: &str = "LANTING_PROJECT_DOC_MAX_BYTES";
const DEFAULT_PROJECT_DOC_MAX_BYTES: usize = 32 * 1024;
const MAX_PROJECT_DOC_MAX_BYTES: usize = 256 * 1024;
const ENV_MAX_CONCURRENT_RUNS: &str = "LANTING_MAX_CONCURRENT_RUNS";
const DEFAULT_MAX_CONCURRENT_RUNS: usize = 2;
const ENV_WORKER_TENANT_IDS: &str = "LANTING_WORKER_TENANT_IDS";
const TOOL_CACHE_TTL: Duration = Duration::from_secs(30);
const TEMPORARY_CLEANUP_INTERVAL: Duration = Duration::from_secs(600);
const TEMPORARY_CHAT_TTL_HOURS: i64 = 24;
const TASK_SCAN_INTERVAL: Duration = Duration::from_secs(30);
const TASK_BATCH_LIMIT: i64 = 8;
const AUDIT_DELIVERY_IDLE_BACKOFF: Duration = Duration::from_secs(2);
const AUDIT_DELIVERY_TIMEOUT: Duration = Duration::from_secs(10);
const AUDIT_DELIVERY_RETENTION_DAYS: i64 = 30;
const MAX_COMMAND_RULE_FILES: usize = 64;
const MAX_COMMAND_RULE_FILE_BYTES: u64 = 128 * 1024;
const MAX_COMMAND_RULES_TOTAL_BYTES: usize = 512 * 1024;

fn worker_tenant_ids(default: TenantId, raw: Option<&str>) -> Result<Vec<TenantId>, String> {
    let Some(raw) = raw.map(str::trim).filter(|value| !value.is_empty()) else {
        return Ok(vec![default]);
    };
    let mut tenants = Vec::new();
    for value in raw.split(',') {
        let value = value.trim();
        if value.is_empty() {
            return Err("tenant list contains an empty entry".to_owned());
        }
        let tenant_id = value
            .parse::<TenantId>()
            .map_err(|_| format!("{value:?} is not a UUID"))?;
        if !tenants.contains(&tenant_id) {
            tenants.push(tenant_id);
        }
    }
    Ok(tenants)
}

#[tokio::main]
async fn main() -> ExitCode {
    let config = Config::from_env();
    init_tracing(&config.log_level);

    let auth_config = AuthConfig::from_env();
    auth_config.log_startup();
    let principal = auth_config.principal();
    let configured_tenants = std::env::var(ENV_WORKER_TENANT_IDS)
        .ok()
        .filter(|value| !value.trim().is_empty());
    let tenant_ids = match worker_tenant_ids(principal.tenant_id, configured_tenants.as_deref()) {
        Ok(ids) => ids,
        Err(message) => {
            eprintln!("lanting worker: invalid {ENV_WORKER_TENANT_IDS}: {message}");
            return ExitCode::from(1);
        }
    };

    let store = match Store::connect(&config.database_url).await {
        Ok(store) => store,
        Err(err) => {
            eprintln!(
                "lanting worker: could not connect to the database at LANTING_DATABASE_URL: {err}"
            );
            return ExitCode::from(1);
        }
    };

    if configured_tenants.is_none() {
        // Local dev mode derives a deterministic scope from the dev token.
        // Explicit tenant lists are provisioned by the identity/deployment
        // control plane, so the worker must not create placeholder users in
        // production tenants.
        if lanting_auth::local_auth_enabled() {
            let workspace_name =
                std::env::var("LANTING_WORKSPACE_NAME").unwrap_or_else(|_| "Lanting".to_owned());
            if let Err(err) = lanting_store::local_auth::ensure_local_scope(
                &store,
                principal.tenant_id,
                principal.space_id,
                &workspace_name,
            )
            .await
            {
                eprintln!(
                    "lanting worker: could not ensure the local tenant and root space exist: {err}"
                );
                return ExitCode::from(1);
            }
            tracing::info!(
                tenant_id = %principal.tenant_id,
                space_id = %principal.space_id,
                "ensured the local tenant and root space exist"
            );
        } else {
            if let Err(err) = provisioning::ensure_dev_scope(
                &store,
                principal.tenant_id,
                principal.space_id,
                principal.user_id,
                principal.role,
            )
            .await
            {
                eprintln!(
                    "lanting worker: could not ensure the dev tenant, space and membership exist: {err}"
                );
                return ExitCode::from(1);
            }
            tracing::info!(
                tenant_id = %principal.tenant_id,
                space_id = %principal.space_id,
                user_id = %principal.user_id,
                role = %principal.role,
                "ensured the dev tenant, space and membership exist"
            );
        }
    }

    let redis = open_redis(&config.redis_url).await;
    let publisher: Arc<dyn EventPublisher> = match &redis {
        Some(client) => Arc::new(RedisPublisher::new(client.clone())),
        None => Arc::new(MemoryPublisher::new()),
    };
    let cancel = Arc::new(CancelRegistry::new(redis.clone()));
    let cipher = match Cipher::from_env() {
        Ok(cipher) => Some(cipher),
        Err(lanting_store::crypto::CryptoError::MissingKey) => {
            tracing::info!("LANTING_MASTER_KEY is unset; database model configuration is disabled");
            None
        }
        Err(err) => {
            tracing::warn!(error = %err, "LANTING_MASTER_KEY is invalid; database model configuration is disabled");
            None
        }
    };
    let model_resolver = Arc::new(ModelResolver::new(store.clone(), cipher.clone()));
    // Every production run is resolved from an exact database reference. The
    // executor still needs a concrete fallback for unit-oriented construction;
    // it is never selected when the resolver below is installed.
    let provider: Arc<dyn ModelProvider> = Arc::new(MockProvider::new(vec![ScriptedTurn::text(
        "model configuration is required",
    )]));
    let computerd_url = std::env::var(ENV_COMPUTERD_HTTP_URL)
        .ok()
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(|| {
            let gateway = std::env::var("LANTING_GATEWAY_URL").unwrap_or_default();
            let executor_token = std::env::var("LANTING_LOCAL_EXECUTOR_TOKEN").unwrap_or_default();
            if !gateway.trim().is_empty() && !executor_token.trim().is_empty() {
                format!(
                    "{}/local-executor/proxy/{{tenant_id}}/{{space_id}}/{{user_id}}",
                    gateway.trim_end_matches('/')
                )
            } else {
                DEFAULT_COMPUTERD_HTTP_URL.to_owned()
            }
        });
    let provider_resolver = Arc::new(WorkerProviderResolver::new(model_resolver.clone()));
    let tools = Arc::new(SpaceScopedTools::new(
        store.clone(),
        model_resolver.clone(),
        computerd_url.clone(),
        provider_resolver.clone(),
    ));
    let hooks = Arc::new(WorkspaceHooks::new(store.clone(), computerd_url.clone()));
    let project_docs = Arc::new(ComputerProjectDocs::new(store.clone(), computerd_url));
    let executor = Arc::new(
        RunExecutor::new(provider, publisher, cancel)
            .with_tools(tools)
            .with_hooks(hooks)
            .with_project_docs(project_docs)
            .with_provider_resolver(provider_resolver.clone()),
    );
    tokio::spawn(feishu_connector_loop(
        store.clone(),
        tenant_ids.clone(),
        cipher,
    ));
    // Second line of defence for `LANTING_QUOTA_MAX_RUNS_PER_DAY`: the gateway
    // refuses to create a run over the limit, the worker refuses to claim one.
    let quota = Quota::from_env();

    tracing::info!(
        tenant_count = tenant_ids.len(),
        max_runs_per_day = quota.max_runs_per_day(),
        "lanting worker started"
    );

    // A dedicated task flips the flag so a run in flight is never interrupted.
    let shutdown = Arc::new(AtomicBool::new(false));
    {
        let flag = shutdown.clone();
        tokio::spawn(async move {
            if tokio::signal::ctrl_c().await.is_ok() {
                tracing::info!("shutdown signal received; finishing the current run and document");
                flag.store(true, Ordering::SeqCst);
            }
        });
    }

    // The ingestion pipeline runs beside the run loop instead of inside it: a
    // slow embedding call must not delay a queued run, and an empty document
    // queue must not delay a run either.
    let ingest = tokio::spawn(ingest_loop(
        store.clone(),
        tenant_ids.clone(),
        model_resolver.clone(),
        S3Store::from_env(),
        shutdown.clone(),
    ));
    let memory_embeddings = tokio::spawn(reembed_memory_loop(
        store.clone(),
        tenant_ids.clone(),
        model_resolver,
        shutdown.clone(),
    ));
    let audit_delivery = tokio::spawn(audit_delivery_loop(
        store.clone(),
        tenant_ids.clone(),
        shutdown.clone(),
    ));

    let max_concurrent = std::env::var(ENV_MAX_CONCURRENT_RUNS)
        .ok()
        .and_then(|value| value.trim().parse::<usize>().ok())
        .unwrap_or(DEFAULT_MAX_CONCURRENT_RUNS)
        .max(2);
    let permits = Arc::new(tokio::sync::Semaphore::new(max_concurrent));
    let mut tasks = tokio::task::JoinSet::new();
    let mut next_tenant = 0usize;
    let mut last_temporary_cleanup: Option<Instant> = None;
    let mut last_task_scan: Option<Instant> = None;
    let default_run_model = "";

    while !shutdown.load(Ordering::SeqCst) {
        while let Some(result) = tasks.try_join_next() {
            if let Err(err) = result {
                tracing::error!(error = %err, "run task panicked");
            }
        }
        if last_temporary_cleanup.is_none_or(|last| last.elapsed() >= TEMPORARY_CLEANUP_INTERVAL) {
            purge_temporary_sessions(&store, &tenant_ids).await;
            purge_retained_sessions(&store, &tenant_ids).await;
            purge_audit_webhook_deliveries(&store, &tenant_ids).await;
            match store.purge_expired_artifact_exports().await {
                Ok(deleted) if deleted > 0 => {
                    tracing::info!(deleted, "purged expired artifact export tickets");
                }
                Ok(_) => {}
                Err(err) => {
                    tracing::warn!(error = %err, "artifact export ticket cleanup failed");
                }
            }
            match store.purge_expired_file_exports().await {
                Ok(deleted) if deleted > 0 => {
                    tracing::info!(deleted, "purged expired file export tickets");
                }
                Ok(_) => {}
                Err(err) => {
                    tracing::warn!(error = %err, "file export ticket cleanup failed");
                }
            }
            match store.purge_expired_saml_state().await {
                Ok(deleted) if deleted > 0 => {
                    tracing::info!(deleted, "purged expired SAML state");
                }
                Ok(_) => {}
                Err(err) => {
                    tracing::warn!(error = %err, "SAML state cleanup failed");
                }
            }
            last_temporary_cleanup = Some(Instant::now());
        }
        if last_task_scan.is_none_or(|last| last.elapsed() >= TASK_SCAN_INTERVAL) {
            enqueue_due_tasks(&store, &tenant_ids, default_run_model).await;
            last_task_scan = Some(Instant::now());
        }
        let permit = match permits.clone().acquire_owned().await {
            Ok(permit) => permit,
            Err(_) => break,
        };
        let (quota_from, quota_to) = Quota::today();
        let max_runs_per_day = quota.max_runs_per_day().min(i64::MAX as u64) as i64;
        match claim_next_round_robin(
            &store,
            &tenant_ids,
            &mut next_tenant,
            quota_from,
            quota_to,
            max_runs_per_day,
        )
        .await
        {
            Ok(Some((run_tenant, run))) => {
                let executor = executor.clone();
                let store = store.clone();
                let provider_resolver = provider_resolver.clone();
                tasks.spawn(async move {
                    let _permit = permit;
                    let outcome = execute(executor.as_ref(), &store, &run, run_tenant).await;
                    if let Some(status) = outcome.filter(|status| {
                        matches!(
                            status,
                            lanting_types::RunStatus::Completed
                                | lanting_types::RunStatus::Failed
                                | lanting_types::RunStatus::Cancelled
                        )
                    }) {
                        if let Err(err) = finish_goal_run(&store, run_tenant, run.id, status).await
                        {
                            tracing::warn!(
                                run_id = %run.id,
                                error = %err,
                                "could not update the goal after the run finished"
                            );
                        }
                        refresh_summary(
                            &store,
                            provider_resolver.as_ref(),
                            run_tenant,
                            run.space_id,
                            run.session_id,
                            &run.model,
                        )
                        .await;
                    }
                });
            }
            Ok(None) => {
                drop(permit);
                tokio::time::sleep(IDLE_BACKOFF).await;
            }
            Err(err) => {
                drop(permit);
                tracing::warn!(error = %err, "could not claim a run");
                tokio::time::sleep(IDLE_BACKOFF).await;
            }
        }
    }

    // Let the document in flight finish before the process exits.
    if let Err(err) = ingest.await {
        tracing::error!(error = %err, "the ingestion loop panicked");
    }
    if let Err(err) = memory_embeddings.await {
        tracing::error!(error = %err, "the memory embedding loop panicked");
    }
    if let Err(err) = audit_delivery.await {
        tracing::error!(error = %err, "the audit delivery loop panicked");
    }
    while let Some(result) = tasks.join_next().await {
        if let Err(err) = result {
            tracing::error!(error = %err, "run task panicked during shutdown");
        }
    }

    tracing::info!("lanting worker stopped");
    ExitCode::SUCCESS
}

#[derive(Clone, Debug)]
struct FeishuInbound {
    message_id: String,
    chat_id: String,
    thread_id: Option<String>,
    sender_id: String,
    chat_type: String,
    mentions_bot: bool,
    text: String,
}

fn feishu_event_text(content: &str) -> String {
    let Ok(value) = serde_json::from_str::<serde_json::Value>(content) else {
        return String::new();
    };
    if let Some(text) = value.get("text").and_then(serde_json::Value::as_str) {
        return text
            .split_whitespace()
            .filter(|token| !token.starts_with("@_user_"))
            .collect::<Vec<_>>()
            .join(" ");
    }
    fn collect(value: &serde_json::Value, output: &mut Vec<String>) {
        match value {
            serde_json::Value::Object(object) => {
                if let Some(text) = object.get("text").and_then(serde_json::Value::as_str) {
                    output.push(text.to_owned());
                }
                for child in object.values() {
                    collect(child, output);
                }
            }
            serde_json::Value::Array(values) => {
                for child in values {
                    collect(child, output);
                }
            }
            _ => {}
        }
    }
    let mut output = Vec::new();
    collect(&value, &mut output);
    output.join(" ")
}

fn parse_feishu_inbound(payload: &[u8]) -> Option<FeishuInbound> {
    let value: serde_json::Value = serde_json::from_slice(payload).ok()?;
    if value
        .pointer("/header/event_type")
        .and_then(serde_json::Value::as_str)
        != Some("im.message.receive_v1")
    {
        return None;
    }
    let message = value.pointer("/event/message")?;
    let sender_id = value
        .pointer("/event/sender/sender_id/open_id")
        .and_then(serde_json::Value::as_str)?
        .to_owned();
    let message_id = message.get("message_id")?.as_str()?.to_owned();
    let chat_id = message.get("chat_id")?.as_str()?.to_owned();
    let chat_type = message.get("chat_type")?.as_str()?.to_owned();
    let message_type = message
        .get("message_type")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("text");
    let content = message
        .get("content")
        .and_then(serde_json::Value::as_str)
        .unwrap_or_default();
    let text = if matches!(message_type, "text" | "post") {
        feishu_event_text(content)
    } else {
        String::new()
    };
    let mentions_bot = message
        .get("mentions")
        .and_then(serde_json::Value::as_array)
        .is_some_and(|mentions| !mentions.is_empty());
    Some(FeishuInbound {
        message_id,
        chat_id,
        thread_id: message
            .get("thread_id")
            .and_then(serde_json::Value::as_str)
            .map(str::to_owned),
        sender_id,
        chat_type,
        mentions_bot,
        text,
    })
}

async fn feishu_connector_loop(
    store: Store,
    tenant_ids: Vec<TenantId>,
    cipher: Option<lanting_store::crypto::Cipher>,
) {
    let Some(cipher) = cipher else {
        return;
    };
    let mut running = HashMap::<
        (TenantId, uuid::Uuid),
        (tokio::task::JoinHandle<()>, tokio::task::JoinHandle<()>),
    >::new();
    loop {
        let mut active = HashSet::<(TenantId, uuid::Uuid)>::new();
        for tenant_id in &tenant_ids {
            let bots = match store.list_feishu_runtime_bots(*tenant_id).await {
                Ok(bots) => bots,
                Err(err) => {
                    tracing::warn!(%tenant_id, error = %err, "could not list Feishu bots");
                    continue;
                }
            };
            for bot in bots {
                let key = (*tenant_id, bot.id);
                active.insert(key);
                if running.contains_key(&key) {
                    continue;
                }
                let secret = cipher
                    .decrypt(&bot.app_secret_ciphertext, &bot.app_secret_nonce)
                    .ok()
                    .and_then(|bytes| String::from_utf8(bytes).ok());
                let Some(secret) = secret else {
                    tracing::warn!(bot_id = %bot.id, "could not decrypt Feishu app secret");
                    continue;
                };
                let store = store.clone();
                let app_id = bot.app_id.clone();
                let (mut events, connection) =
                    match lanting_feishu::spawn_bot(app_id.clone(), secret.clone()).await {
                        Ok(connection) => connection,
                        Err(err) => {
                            tracing::warn!(%app_id, error = %err, "could not start Feishu bot");
                            continue;
                        }
                    };
                let processor = tokio::spawn(async move {
                    let client = reqwest::Client::new();
                    while let Some(payload) = events.recv().await {
                        if let Some(inbound) = parse_feishu_inbound(&payload) {
                            process_feishu_message(&store, &bot, &secret, &client, inbound).await;
                        }
                    }
                });
                running.insert(key, (connection, processor));
            }
        }
        running.retain(|key, (connection, processor)| {
            if active.contains(key) {
                true
            } else {
                connection.abort();
                processor.abort();
                false
            }
        });
        tokio::time::sleep(std::time::Duration::from_secs(10)).await;
    }
}

async fn process_feishu_message(
    store: &Store,
    bot: &lanting_store::connector_bots::FeishuBotRuntimeRow,
    app_secret: &str,
    client: &reqwest::Client,
    inbound: FeishuInbound,
) {
    let tenant_id = TenantId::new(bot.tenant_id);
    let reply_in_thread = inbound.chat_type == "group";
    if inbound.chat_type == "group" && !inbound.mentions_bot {
        return;
    }
    let linked = store
        .feishu_route_context(tenant_id, bot.id, &inbound.sender_id, bot.space_id)
        .await
        .ok()
        .flatten();
    let Some(user_id) = linked else {
        let text = "请先打开 Lanting 完成飞书账号绑定并加入对应空间，再与我对话。";
        let result = send_feishu_reply(
            client,
            &bot.app_id,
            app_secret,
            &inbound.message_id,
            text,
            reply_in_thread,
        )
        .await;
        let (reply_id, error) = match &result {
            Ok(reply_id) => (Some(reply_id.as_str()), None),
            Err(error) => (None, Some(error.as_str())),
        };
        let _ = store
            .finish_feishu_event(tenant_id, bot.id, &inbound.message_id, reply_id, error)
            .await;
        return;
    };
    if inbound.text.trim().is_empty() {
        let _ = send_feishu_reply(
            client,
            &bot.app_id,
            app_secret,
            &inbound.message_id,
            "目前只支持文本和富文本消息，请直接输入问题。",
            reply_in_thread,
        )
        .await;
        return;
    }
    let thread = inbound.thread_id.clone().unwrap_or_else(|| {
        if inbound.chat_type == "group" {
            inbound.message_id.clone()
        } else {
            "direct".to_owned()
        }
    });
    let task_id = match store
        .prepare_feishu_run(
            tenant_id,
            bot,
            &inbound.message_id,
            &inbound.chat_id,
            &thread,
            user_id,
            inbound.text.trim(),
        )
        .await
    {
        Ok(Some(task_id)) => task_id,
        Ok(None) => return,
        Err(err) => {
            tracing::warn!(error = %err, "could not prepare Feishu run");
            return;
        }
    };
    let reply = match wait_for_feishu_reply(store, tenant_id, task_id).await {
        Ok(text) => text,
        Err(error) => {
            let _ = store
                .finish_feishu_event(tenant_id, bot.id, &inbound.message_id, None, Some(&error))
                .await;
            let _ = send_feishu_reply(
                client,
                &bot.app_id,
                app_secret,
                &inbound.message_id,
                "这次运行没有完成，请在 Lanting 中查看详情。",
                reply_in_thread,
            )
            .await;
            return;
        }
    };
    match send_feishu_reply(
        client,
        &bot.app_id,
        app_secret,
        &inbound.message_id,
        &reply,
        reply_in_thread,
    )
    .await
    {
        Ok(reply_id) => {
            let _ = store
                .finish_feishu_event(
                    tenant_id,
                    bot.id,
                    &inbound.message_id,
                    Some(&reply_id),
                    None,
                )
                .await;
        }
        Err(error) => {
            let _ = store
                .finish_feishu_event(tenant_id, bot.id, &inbound.message_id, None, Some(&error))
                .await;
        }
    }
}

async fn wait_for_feishu_reply(
    store: &Store,
    tenant_id: TenantId,
    task_id: uuid::Uuid,
) -> Result<String, String> {
    let mut run_id = None;
    for _ in 0..300 {
        let mut tx = store
            .begin_tenant(tenant_id)
            .await
            .map_err(|err| err.to_string())?;
        if let Ok(task) = lanting_store::tasks::get(&mut tx, task_id).await {
            run_id = task.last_run_id;
        }
        tx.commit().await.map_err(|err| err.to_string())?;
        if run_id.is_some() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    }
    let run_id = run_id.ok_or_else(|| "connector task did not start".to_owned())?;
    for _ in 0..1800 {
        let mut tx = store
            .begin_tenant(tenant_id)
            .await
            .map_err(|err| err.to_string())?;
        let run = lanting_store::runs::get(&mut tx, run_id)
            .await
            .map_err(|err| err.to_string())?;
        match run.status {
            RunStatus::Completed => {
                let messages =
                    lanting_store::messages::list_all_by_session(&mut tx, run.session_id)
                        .await
                        .map_err(|err| err.to_string())?;
                tx.commit().await.map_err(|err| err.to_string())?;
                let text = messages
                    .into_iter()
                    .rev()
                    .find(|message| {
                        message.role == Role::Assistant && message.run_id == Some(run_id)
                    })
                    .map(|message| {
                        message
                            .parts
                            .into_iter()
                            .filter_map(|part| match part {
                                Part::Text { text } => Some(text),
                                _ => None,
                            })
                            .collect::<Vec<_>>()
                            .join("\n")
                    })
                    .filter(|text| !text.trim().is_empty())
                    .ok_or_else(|| "run completed without a text reply".to_owned())?;
                return Ok(text);
            }
            RunStatus::Failed | RunStatus::Cancelled => {
                return Err("connector run failed".to_owned());
            }
            _ => {}
        }
        tx.commit().await.map_err(|err| err.to_string())?;
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    }
    Err("connector run timed out".to_owned())
}

async fn feishu_tenant_token(
    client: &reqwest::Client,
    app_id: &str,
    app_secret: &str,
) -> Result<String, String> {
    let value: serde_json::Value = client
        .post("https://open.feishu.cn/open-apis/auth/v3/tenant_access_token/internal")
        .json(&serde_json::json!({
            "app_id": app_id,
            "app_secret": app_secret,
        }))
        .send()
        .await
        .and_then(reqwest::Response::error_for_status)
        .map_err(|err| err.to_string())?
        .json()
        .await
        .map_err(|err| err.to_string())?;
    value
        .get("tenant_access_token")
        .and_then(serde_json::Value::as_str)
        .map(str::to_owned)
        .ok_or_else(|| "Feishu omitted tenant_access_token".to_owned())
}

async fn send_feishu_reply(
    client: &reqwest::Client,
    app_id: &str,
    app_secret: &str,
    message_id: &str,
    text: &str,
    reply_in_thread: bool,
) -> Result<String, String> {
    let token = feishu_tenant_token(client, app_id, app_secret).await?;
    let chunks = text
        .chars()
        .collect::<Vec<_>>()
        .chunks(3500)
        .map(|chunk| chunk.iter().collect::<String>())
        .collect::<Vec<_>>();
    let mut last_id = String::new();
    for (index, chunk) in chunks.into_iter().enumerate() {
        let request_uuid =
            hex::encode(&Sha256::digest(format!("{message_id}:{index}").as_bytes())[..16]);
        let mut last_error = String::new();
        let mut delivered = None;
        for attempt in 0..3 {
            let result: Result<reqwest::Response, String> = client
                .post(format!(
                    "https://open.feishu.cn/open-apis/im/v1/messages/{message_id}/reply"
                ))
                .bearer_auth(&token)
                .json(&serde_json::json!({
                    "msg_type": "text",
                    "content": serde_json::json!({"text": chunk}).to_string(),
                    "reply_in_thread": reply_in_thread,
                    "uuid": request_uuid,
                }))
                .send()
                .await
                .and_then(reqwest::Response::error_for_status)
                .map_err(|err| err.to_string());
            match result {
                Ok(response) => {
                    let value: serde_json::Value =
                        response.json().await.map_err(|err| err.to_string())?;
                    if value.get("code").and_then(serde_json::Value::as_i64) == Some(0) {
                        delivered = Some(
                            value
                                .pointer("/data/message_id")
                                .and_then(serde_json::Value::as_str)
                                .unwrap_or_default()
                                .to_owned(),
                        );
                        break;
                    }
                    last_error = value.to_string();
                }
                Err(error) => last_error = error,
            }
            if attempt < 2 {
                tokio::time::sleep(std::time::Duration::from_millis(250 * (attempt + 1) as u64))
                    .await;
            }
        }
        let delivered = delivered.ok_or(last_error)?;
        last_id = delivered;
    }
    Ok(last_id)
}

async fn purge_temporary_sessions(store: &Store, tenant_ids: &[TenantId]) {
    let cutoff = chrono::Utc::now() - chrono::Duration::hours(TEMPORARY_CHAT_TTL_HOURS);
    for tenant_id in tenant_ids {
        let result = async {
            let mut tx = store.begin_tenant(*tenant_id).await?;
            let deleted = sessions::purge_temporary(&mut tx, cutoff).await?;
            tx.commit().await?;
            Ok::<_, lanting_store::StoreError>(deleted)
        }
        .await;
        match result {
            Ok(deleted) if deleted > 0 => {
                tracing::info!(tenant_id = %tenant_id, deleted, "purged expired temporary chats");
            }
            Ok(_) => {}
            Err(err) => {
                tracing::warn!(tenant_id = %tenant_id, error = %err, "temporary chat cleanup failed");
            }
        }
    }
}

async fn purge_audit_webhook_deliveries(store: &Store, tenant_ids: &[TenantId]) {
    let cutoff = chrono::Utc::now() - chrono::Duration::days(AUDIT_DELIVERY_RETENTION_DAYS);
    for tenant_id in tenant_ids {
        let result = async {
            let mut tx = store.begin_tenant(*tenant_id).await?;
            let deleted = audit_webhooks::purge_old(&mut tx, cutoff).await?;
            tx.commit().await?;
            Ok::<_, lanting_store::StoreError>(deleted)
        }
        .await;
        match result {
            Ok(deleted) if deleted > 0 => {
                tracing::info!(tenant_id = %tenant_id, deleted, "purged audit webhook deliveries");
            }
            Ok(_) => {}
            Err(err) => {
                tracing::warn!(tenant_id = %tenant_id, error = %err, "audit delivery cleanup failed");
            }
        }
    }
}

async fn purge_retained_sessions(store: &Store, tenant_ids: &[TenantId]) {
    for tenant_id in tenant_ids {
        let result = async {
            let mut tx = store.begin_tenant(*tenant_id).await?;
            let policies = integrations::retention_policies(&mut tx).await?;
            let now = chrono::Utc::now();
            let mut deleted = 0u64;
            for (space_id, days) in policies {
                let cutoff = now - chrono::Duration::days(i64::from(days));
                deleted += sessions::purge_older_than(&mut tx, space_id, cutoff).await?;
            }
            tx.commit().await?;
            Ok::<_, lanting_store::StoreError>(deleted)
        }
        .await;
        match result {
            Ok(deleted) if deleted > 0 => {
                tracing::info!(tenant_id = %tenant_id, deleted, "purged sessions past retention policy");
            }
            Ok(_) => {}
            Err(err) => {
                tracing::warn!(tenant_id = %tenant_id, error = %err, "retention cleanup failed");
            }
        }
    }
}

async fn enqueue_due_tasks(store: &Store, tenant_ids: &[TenantId], default_model: &str) {
    let now = chrono::Utc::now();
    for tenant_id in tenant_ids {
        let result = async {
            let mut tx = store.begin_tenant(*tenant_id).await?;
            let due = tasks::claim_due(&mut tx, now, TASK_BATCH_LIMIT).await?;
            let mut enqueued = 0usize;
            for task in due {
                let existing_session = match task.session_id {
                    Some(session_id) => {
                        sessions::get(&mut tx, session_id)
                            .await
                            .ok()
                            .filter(|session| {
                                session.space_id == task.space_id
                                    && !session.temporary
                                    && !session.archived
                            })
                    }
                    None => None,
                };
                let effective_project_id = match existing_session.as_ref() {
                    Some(session) => session.project_id,
                    None => task.project_id,
                };
                let settings = integrations::get_space_settings(&mut tx, task.space_id).await?;
                let project_model = match effective_project_id {
                    Some(project_id) => projects::get(&mut tx, project_id)
                        .await
                        .ok()
                        .and_then(|project| project.default_model),
                    None => None,
                };
                let model = scheduled_task_model(
                    task.model.as_deref(),
                    project_model.as_deref(),
                    settings.default_model.as_deref(),
                    default_model,
                );
                if model.trim().is_empty() {
                    tracing::warn!(
                        task_id = %task.id,
                        "scheduled task has no configured chat model; skipping this run"
                    );
                    continue;
                }
                if let Some(lanting_provider::ModelReference::Config { id, .. }) =
                    lanting_provider::parse_model_reference(&model)
                    && model_configs::get(&mut tx, id)
                        .await
                        .is_ok_and(|config| config.scope == "personal")
                {
                    tracing::warn!(
                        task_id = %task.id,
                        "scheduled tasks require a team model configuration; skipping this run"
                    );
                    continue;
                }
                if !settings.allowed_models.is_empty()
                    && !settings.allowed_models.iter().any(|allowed| {
                        allowed == &model
                            || lanting_provider::upstream_model_id(allowed)
                                == lanting_provider::upstream_model_id(&model)
                    })
                {
                    tracing::warn!(
                        task_id = %task.id,
                        model = %model,
                        "scheduled task model is no longer allowed in this space; skipping this run"
                    );
                    continue;
                }
                let session_id = match existing_session {
                    Some(session) => session.id,
                    None => {
                        sessions::create(
                            &mut tx,
                            sessions::NewSession {
                                space_id: task.space_id,
                                project_id: effective_project_id,
                                title: &task.name,
                                temporary: false,
                                group_chat: false,
                                created_by_user_id: task.user_id,
                            },
                        )
                        .await?
                        .id
                    }
                };
                let run = runs::create(
                    &mut tx,
                    runs::NewRun {
                        session_id,
                        parent_run_id: None,
                        agent_id: task.agent_id,
                        created_by_user_id: task.user_id,
                        model: &model,
                        budget: None,
                    },
                )
                .await?;
                messages::insert(
                    &mut tx,
                    messages::NewMessage {
                        session_id,
                        role: Role::User,
                        parts: &[lanting_types::Part::Text {
                            text: task.prompt.clone(),
                        }],
                        run_id: Some(run.id),
                    },
                )
                .await?;
                tasks::record_run(&mut tx, task.id, run.id, now).await?;
                if let Some(user_id) = task.user_id {
                    let link = format!("session:{session_id}");
                    notifications::create(
                        &mut tx,
                        notifications::NewNotification {
                            space_id: task.space_id,
                            user_id,
                            kind: "task",
                            title: "定时任务已运行",
                            body: &task.name,
                            link: Some(&link),
                        },
                    )
                    .await?;
                }
                enqueued += 1;
            }
            tx.commit().await?;
            Ok::<_, lanting_store::StoreError>(enqueued)
        }
        .await;
        match result {
            Ok(count) if count > 0 => {
                tracing::info!(tenant_id = %tenant_id, count, "enqueued scheduled task runs");
            }
            Ok(_) => {}
            Err(err) => {
                tracing::warn!(tenant_id = %tenant_id, error = %err, "scheduled task scan failed");
            }
        }
    }
}

fn scheduled_task_model(
    task_model: Option<&str>,
    project_model: Option<&str>,
    workspace_model: Option<&str>,
    deployment_default: &str,
) -> String {
    [task_model, project_model, workspace_model]
        .into_iter()
        .flatten()
        .map(str::trim)
        .find(|value| !value.is_empty())
        .unwrap_or(deployment_default)
        .to_owned()
}

struct ImageGenerateTool {
    resolver: Arc<dyn ModelProviderResolver>,
}

impl ImageGenerateTool {
    fn new(resolver: Arc<dyn ModelProviderResolver>) -> Self {
        Self { resolver }
    }
}

#[async_trait::async_trait]
impl Tool for ImageGenerateTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "generate_image".to_owned(),
            description:
                "Generate an image from a text prompt and attach it to the assistant response"
                    .to_owned(),
            schema: serde_json::json!({
                "type": "object",
                "properties": {
                    "prompt": {"type": "string"},
                    "model": {"type": "string"},
                    "size": {"enum": ["1024x1024", "1536x1024", "1024x1536"]},
                    "quality": {"enum": ["auto", "low", "medium", "high"]},
                    "count": {"type": "integer", "minimum": 1, "maximum": 4}
                },
                "required": ["prompt"]
            }),
        }
    }

    fn approval(&self) -> ApprovalPolicy {
        ApprovalPolicy::Auto
    }

    async fn execute(
        &self,
        ctx: &ToolContext,
        args: serde_json::Value,
    ) -> Result<ToolOutput, ToolError> {
        let prompt = args
            .get("prompt")
            .and_then(serde_json::Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .ok_or_else(|| ToolError::InvalidArguments("prompt is required".to_owned()))?;
        let model = args
            .get("model")
            .and_then(serde_json::Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .unwrap_or("gpt-image-1");
        let selector = if model.contains(':') {
            model.to_owned()
        } else {
            format!("openai:{model}")
        };
        let provider = self
            .resolver
            .resolve(ctx.tenant_id, ctx.space_id, ctx.user_id, &selector)
            .await
            .map_err(ToolError::Daemon)?;
        let response = provider
            .generate_image(ImageRequest {
                model: lanting_provider::upstream_model_id(&selector).to_owned(),
                prompt: prompt.to_owned(),
                count: args
                    .get("count")
                    .and_then(serde_json::Value::as_u64)
                    .unwrap_or(1)
                    .clamp(1, 4) as u8,
                size: args
                    .get("size")
                    .and_then(serde_json::Value::as_str)
                    .map(str::to_owned),
                quality: args
                    .get("quality")
                    .and_then(serde_json::Value::as_str)
                    .map(str::to_owned),
            })
            .await
            .map_err(|err| ToolError::Daemon(err.to_string()))?;
        let mut image_urls = Vec::new();
        for image in response.images {
            if let Some(data) = image.b64_json {
                image_urls.push(format!("data:image/png;base64,{data}"));
            } else if let Some(url) = image.url {
                image_urls.push(url);
            }
        }
        if image_urls.is_empty() {
            return Ok(ToolOutput {
                content: "image provider returned no images".to_owned(),
                is_error: true,
                image_urls,
                video_urls: Vec::new(),
                file_outputs: Vec::new(),
            });
        }
        let content = serde_json::json!({
            "status": "generated",
            "model": model,
            "count": image_urls.len(),
            "revised_prompt": response.revised_prompt
        })
        .to_string();
        Ok(ToolOutput {
            content,
            is_error: false,
            image_urls,
            video_urls: Vec::new(),
            file_outputs: Vec::new(),
        })
    }
}

struct EditImageTool {
    resolver: Arc<dyn ModelProviderResolver>,
    store: Option<Store>,
}

impl EditImageTool {
    fn new(resolver: Arc<dyn ModelProviderResolver>, store: Store) -> Self {
        Self {
            resolver,
            store: Some(store),
        }
    }

    #[cfg(test)]
    fn with_provider(resolver: Arc<dyn ModelProviderResolver>) -> Self {
        Self {
            resolver,
            store: None,
        }
    }

    async fn latest_image(&self, ctx: &ToolContext) -> Result<ImageEditInput, ToolError> {
        let Some(store) = &self.store else {
            return Err(ToolError::InvalidArguments(
                "image is required when no conversation history is available".to_owned(),
            ));
        };
        let mut tx = store
            .begin_tenant(ctx.tenant_id)
            .await
            .map_err(|err| ToolError::Daemon(err.to_string()))?;
        let rows = messages::list_all_by_session(&mut tx, ctx.session_id)
            .await
            .map_err(|err| ToolError::Daemon(err.to_string()))?;
        let _ = tx.commit().await;
        for message in rows.iter().rev() {
            for part in message.parts.iter().rev() {
                if let lanting_types::Part::Image { url } = part {
                    return decode_image_input(url, "source.png");
                }
            }
        }
        Err(ToolError::InvalidArguments(
            "no image found in this conversation; attach an image first".to_owned(),
        ))
    }
}

fn decode_image_input(url: &str, filename: &str) -> Result<ImageEditInput, ToolError> {
    let Some(rest) = url.trim().strip_prefix("data:") else {
        return Err(ToolError::InvalidArguments(
            "image must be a data URL; attach or generate the image first".to_owned(),
        ));
    };
    let Some((meta, data)) = rest.split_once(',') else {
        return Err(ToolError::InvalidArguments(
            "image data URL is malformed".to_owned(),
        ));
    };
    let Some(mime) = meta.strip_suffix(";base64") else {
        return Err(ToolError::InvalidArguments(
            "image data URL must be base64 encoded".to_owned(),
        ));
    };
    if !mime.starts_with("image/") {
        return Err(ToolError::InvalidArguments(
            "image data URL must use an image/* MIME type".to_owned(),
        ));
    }
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(data.trim())
        .map_err(|err| ToolError::InvalidArguments(format!("invalid image base64: {err}")))?;
    if bytes.is_empty() {
        return Err(ToolError::InvalidArguments(
            "image file is empty".to_owned(),
        ));
    }
    Ok(ImageEditInput {
        filename: filename.to_owned(),
        mime: mime.to_owned(),
        bytes,
    })
}

#[async_trait::async_trait]
impl Tool for EditImageTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "edit_image".to_owned(),
            description:
                "Edit the latest image in this conversation (or a supplied data-URL image) with a text prompt and attach the edited image"
                    .to_owned(),
            schema: serde_json::json!({
                "type": "object",
                "properties": {
                    "prompt": {"type": "string"},
                    "image": {"type": "string"},
                    "mask": {"type": "string"},
                    "model": {"type": "string"},
                    "size": {"enum": ["1024x1024", "1536x1024", "1024x1536"]},
                    "quality": {"enum": ["auto", "low", "medium", "high"]},
                    "count": {"type": "integer", "minimum": 1, "maximum": 4}
                },
                "required": ["prompt"]
            }),
        }
    }

    fn approval(&self) -> ApprovalPolicy {
        ApprovalPolicy::Auto
    }

    async fn execute(
        &self,
        ctx: &ToolContext,
        args: serde_json::Value,
    ) -> Result<ToolOutput, ToolError> {
        let prompt = args
            .get("prompt")
            .and_then(serde_json::Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .ok_or_else(|| ToolError::InvalidArguments("prompt is required".to_owned()))?;
        let model = args
            .get("model")
            .and_then(serde_json::Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .unwrap_or("gpt-image-1");
        let selector = if model.contains(':') {
            model.to_owned()
        } else {
            format!("openai:{model}")
        };
        let image = match args.get("image").and_then(serde_json::Value::as_str) {
            Some(url) => decode_image_input(url, "source.png")?,
            None => self.latest_image(ctx).await?,
        };
        let mask = match args.get("mask").and_then(serde_json::Value::as_str) {
            Some(url) => Some(decode_image_input(url, "mask.png")?),
            None => None,
        };
        let provider = self
            .resolver
            .resolve(ctx.tenant_id, ctx.space_id, ctx.user_id, &selector)
            .await
            .map_err(ToolError::Daemon)?;
        let response = provider
            .edit_image(EditImageRequest {
                model: lanting_provider::upstream_model_id(&selector).to_owned(),
                prompt: prompt.to_owned(),
                images: vec![image],
                mask,
                size: args
                    .get("size")
                    .and_then(serde_json::Value::as_str)
                    .map(str::to_owned),
                quality: args
                    .get("quality")
                    .and_then(serde_json::Value::as_str)
                    .map(str::to_owned),
                count: args
                    .get("count")
                    .and_then(serde_json::Value::as_u64)
                    .unwrap_or(1)
                    .clamp(1, 4) as u8,
            })
            .await
            .map_err(|err| ToolError::Daemon(err.to_string()))?;
        let mut image_urls = Vec::new();
        for edited in response.images {
            if let Some(data) = edited.b64_json {
                image_urls.push(format!("data:image/png;base64,{data}"));
            } else if let Some(url) = edited.url {
                image_urls.push(url);
            }
        }
        if image_urls.is_empty() {
            return Ok(ToolOutput {
                content: "image provider returned no images".to_owned(),
                is_error: true,
                image_urls,
                video_urls: Vec::new(),
                file_outputs: Vec::new(),
            });
        }
        let content = serde_json::json!({
            "status": "edited",
            "model": model,
            "count": image_urls.len(),
            "revised_prompt": response.revised_prompt
        })
        .to_string();
        Ok(ToolOutput {
            content,
            is_error: false,
            image_urls,
            video_urls: Vec::new(),
            file_outputs: Vec::new(),
        })
    }
}

/// Publishes generated video bytes and returns the token-scoped media path.
#[async_trait::async_trait]
trait VideoPublisher: Send + Sync {
    async fn publish(
        &self,
        ctx: &ToolContext,
        mime: &str,
        bytes: &[u8],
        provider: &str,
        provider_id: Option<&str>,
        model: &str,
    ) -> Result<String, ToolError>;
}

struct StoreVideoPublisher {
    store: Store,
}

#[async_trait::async_trait]
impl VideoPublisher for StoreVideoPublisher {
    async fn publish(
        &self,
        ctx: &ToolContext,
        mime: &str,
        bytes: &[u8],
        provider: &str,
        provider_id: Option<&str>,
        model: &str,
    ) -> Result<String, ToolError> {
        let token = format!(
            "{}{}",
            uuid::Uuid::new_v4().simple(),
            uuid::Uuid::new_v4().simple()
        );
        let token_hash = hex::encode(Sha256::digest(token.as_bytes()));
        let mut tx = self
            .store
            .begin_tenant(ctx.tenant_id)
            .await
            .map_err(|err| ToolError::Daemon(err.to_string()))?;
        media::create(
            &mut tx,
            media::NewGeneratedMedia {
                space_id: ctx.space_id,
                session_id: Some(ctx.session_id),
                run_id: Some(ctx.run_id),
                kind: "video",
                mime,
                bytes,
                token_hash: &token_hash,
                provider: Some(provider),
                provider_id,
                model: Some(model),
            },
        )
        .await
        .map_err(|err| ToolError::Daemon(err.to_string()))?;
        tx.commit()
            .await
            .map_err(|err| ToolError::Daemon(err.to_string()))?;
        Ok(format!("/media/{token}"))
    }
}

struct VideoGenerateTool {
    resolver: Arc<dyn ModelProviderResolver>,
    publisher: Arc<dyn VideoPublisher>,
}

impl VideoGenerateTool {
    fn new(resolver: Arc<dyn ModelProviderResolver>, store: Store) -> Self {
        Self {
            resolver,
            publisher: Arc::new(StoreVideoPublisher { store }),
        }
    }

    #[cfg(test)]
    fn with_publisher(
        resolver: Arc<dyn ModelProviderResolver>,
        publisher: Arc<dyn VideoPublisher>,
    ) -> Self {
        Self {
            resolver,
            publisher,
        }
    }
}

#[async_trait::async_trait]
impl Tool for VideoGenerateTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "generate_video".to_owned(),
            description:
                "Generate a short video clip from a text prompt and attach it to the assistant response"
                    .to_owned(),
            schema: serde_json::json!({
                "type": "object",
                "properties": {
                    "prompt": {"type": "string"},
                    "model": {"type": "string"},
                    "size": {"enum": ["1280x720", "720x1280"]},
                    "seconds": {"type": "integer", "minimum": 4, "maximum": 12}
                },
                "required": ["prompt"]
            }),
        }
    }

    fn approval(&self) -> ApprovalPolicy {
        ApprovalPolicy::Auto
    }

    async fn execute(
        &self,
        ctx: &ToolContext,
        args: serde_json::Value,
    ) -> Result<ToolOutput, ToolError> {
        let prompt = args
            .get("prompt")
            .and_then(serde_json::Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .ok_or_else(|| ToolError::InvalidArguments("prompt is required".to_owned()))?;
        let model = args
            .get("model")
            .and_then(serde_json::Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .unwrap_or("sora-2");
        let selector = if model.contains(':') {
            model.to_owned()
        } else {
            format!("openai:{model}")
        };
        let seconds = args
            .get("seconds")
            .and_then(serde_json::Value::as_u64)
            .unwrap_or(8)
            .clamp(4, 12) as u8;
        let provider = self
            .resolver
            .resolve(ctx.tenant_id, ctx.space_id, ctx.user_id, &selector)
            .await
            .map_err(ToolError::Daemon)?;
        let response = provider
            .generate_video(VideoRequest {
                model: lanting_provider::upstream_model_id(&selector).to_owned(),
                prompt: prompt.to_owned(),
                size: args
                    .get("size")
                    .and_then(serde_json::Value::as_str)
                    .map(str::to_owned),
                seconds: Some(seconds),
            })
            .await
            .map_err(|err| ToolError::Daemon(err.to_string()))?;
        let upstream_model = lanting_provider::upstream_model_id(&selector).to_owned();
        let provider_name = selector.split(':').next().unwrap_or("openai");
        let Some(video) = response.videos.into_iter().next() else {
            return Ok(ToolOutput {
                content: "video provider returned no video".to_owned(),
                is_error: true,
                image_urls: Vec::new(),
                video_urls: Vec::new(),
                file_outputs: Vec::new(),
            });
        };
        let url = self
            .publisher
            .publish(
                ctx,
                &video.mime,
                &video.bytes,
                provider_name,
                video.provider_id.as_deref(),
                &upstream_model,
            )
            .await?;
        let content = serde_json::json!({
            "status": "generated",
            "model": model,
            "count": 1,
            "mime": video.mime,
            "seconds": seconds,
            "provider_id": video.provider_id,
        })
        .to_string();
        Ok(ToolOutput {
            content,
            is_error: false,
            image_urls: Vec::new(),
            video_urls: vec![url],
            file_outputs: Vec::new(),
        })
    }
}

struct RemixVideoTool {
    resolver: Arc<dyn ModelProviderResolver>,
    publisher: Arc<dyn VideoPublisher>,
    store: Option<Store>,
}

impl RemixVideoTool {
    fn new(resolver: Arc<dyn ModelProviderResolver>, store: Store) -> Self {
        Self {
            resolver,
            publisher: Arc::new(StoreVideoPublisher {
                store: store.clone(),
            }),
            store: Some(store),
        }
    }

    #[cfg(test)]
    fn with_publisher(
        resolver: Arc<dyn ModelProviderResolver>,
        publisher: Arc<dyn VideoPublisher>,
    ) -> Self {
        Self {
            resolver,
            publisher,
            store: None,
        }
    }
}

#[async_trait::async_trait]
impl Tool for RemixVideoTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "remix_video".to_owned(),
            description:
                "Remix or extend a previously generated video in this conversation using a text prompt"
                    .to_owned(),
            schema: serde_json::json!({
                "type": "object",
                "properties": {
                    "prompt": {"type": "string"},
                    "video_id": {"type": "string"},
                    "model": {"type": "string"}
                },
                "required": ["prompt"]
            }),
        }
    }

    fn approval(&self) -> ApprovalPolicy {
        ApprovalPolicy::Auto
    }

    async fn execute(
        &self,
        ctx: &ToolContext,
        args: serde_json::Value,
    ) -> Result<ToolOutput, ToolError> {
        let prompt = args
            .get("prompt")
            .and_then(serde_json::Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .ok_or_else(|| ToolError::InvalidArguments("prompt is required".to_owned()))?;
        let model = args
            .get("model")
            .and_then(serde_json::Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .unwrap_or("sora-2");
        let selector = if model.contains(':') {
            model.to_owned()
        } else {
            format!("openai:{model}")
        };
        let explicit_video_id = args
            .get("video_id")
            .and_then(serde_json::Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_owned);
        let video_id = match explicit_video_id {
            Some(video_id) => video_id,
            None => {
                let store = self.store.as_ref().ok_or_else(|| {
                    ToolError::Daemon("store is unavailable for video lookup".to_owned())
                })?;
                let mut tx = store
                    .begin_tenant(ctx.tenant_id)
                    .await
                    .map_err(|err| ToolError::Daemon(err.to_string()))?;
                let latest = media::latest_video_provider(&mut tx, ctx.space_id, ctx.session_id)
                    .await
                    .map_err(|err| ToolError::Daemon(err.to_string()))?;
                tx.commit()
                    .await
                    .map_err(|err| ToolError::Daemon(err.to_string()))?;
                let (_, video_id) = latest.ok_or_else(|| {
                    ToolError::InvalidArguments(
                        "no generated video found in this conversation; generate one first"
                            .to_owned(),
                    )
                })?;
                video_id
            }
        };
        let provider = self
            .resolver
            .resolve(ctx.tenant_id, ctx.space_id, ctx.user_id, &selector)
            .await
            .map_err(ToolError::Daemon)?;
        let response = provider
            .remix_video(RemixVideoRequest {
                video_id,
                prompt: prompt.to_owned(),
            })
            .await
            .map_err(|err| ToolError::Daemon(err.to_string()))?;
        let upstream_model = lanting_provider::upstream_model_id(&selector).to_owned();
        let provider_name = selector.split(':').next().unwrap_or("openai");
        let Some(video) = response.videos.into_iter().next() else {
            return Ok(ToolOutput {
                content: "video provider returned no video".to_owned(),
                is_error: true,
                image_urls: Vec::new(),
                video_urls: Vec::new(),
                file_outputs: Vec::new(),
            });
        };
        let url = self
            .publisher
            .publish(
                ctx,
                &video.mime,
                &video.bytes,
                provider_name,
                video.provider_id.as_deref(),
                &upstream_model,
            )
            .await?;
        let content = serde_json::json!({
            "status": "remixed",
            "model": model,
            "count": 1,
            "provider_id": video.provider_id,
        })
        .to_string();
        Ok(ToolOutput {
            content,
            is_error: false,
            image_urls: Vec::new(),
            video_urls: vec![url],
            file_outputs: Vec::new(),
        })
    }
}

struct VideoStoryboardTool {
    resolver: Arc<dyn ModelProviderResolver>,
    publisher: Arc<dyn VideoPublisher>,
}

impl VideoStoryboardTool {
    fn new(resolver: Arc<dyn ModelProviderResolver>, store: Store) -> Self {
        Self {
            resolver,
            publisher: Arc::new(StoreVideoPublisher { store }),
        }
    }

    #[cfg(test)]
    fn with_publisher(
        resolver: Arc<dyn ModelProviderResolver>,
        publisher: Arc<dyn VideoPublisher>,
    ) -> Self {
        Self {
            resolver,
            publisher,
        }
    }
}

#[async_trait::async_trait]
impl Tool for VideoStoryboardTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "video_storyboard".to_owned(),
            description:
                "Generate a short multi-scene video storyboard by producing one clip per scene in order"
                    .to_owned(),
            schema: serde_json::json!({
                "type": "object",
                "properties": {
                    "scenes": {
                        "type": "array",
                        "minItems": 2,
                        "maxItems": 4,
                        "items": {
                            "type": "object",
                            "properties": {
                                "prompt": {"type": "string"},
                                "seconds": {"type": "integer", "minimum": 4, "maximum": 12}
                            },
                            "required": ["prompt"]
                        }
                    },
                    "model": {"type": "string"},
                    "size": {"enum": ["1280x720", "720x1280"]}
                },
                "required": ["scenes"]
            }),
        }
    }

    fn approval(&self) -> ApprovalPolicy {
        ApprovalPolicy::Auto
    }

    async fn execute(
        &self,
        ctx: &ToolContext,
        args: serde_json::Value,
    ) -> Result<ToolOutput, ToolError> {
        let scenes = args
            .get("scenes")
            .and_then(serde_json::Value::as_array)
            .ok_or_else(|| ToolError::InvalidArguments("scenes is required".to_owned()))?;
        if !(2..=4).contains(&scenes.len()) {
            return Err(ToolError::InvalidArguments(
                "storyboard requires between 2 and 4 scenes".to_owned(),
            ));
        }
        let mut parsed = Vec::with_capacity(scenes.len());
        for (index, scene) in scenes.iter().enumerate() {
            let prompt = scene
                .get("prompt")
                .and_then(serde_json::Value::as_str)
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .ok_or_else(|| {
                    ToolError::InvalidArguments(format!("scene {} prompt is required", index + 1))
                })?
                .to_owned();
            let seconds = scene
                .get("seconds")
                .and_then(serde_json::Value::as_u64)
                .unwrap_or(8)
                .clamp(4, 12) as u8;
            parsed.push((prompt, seconds));
        }
        let model = args
            .get("model")
            .and_then(serde_json::Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .unwrap_or("sora-2");
        let selector = if model.contains(':') {
            model.to_owned()
        } else {
            format!("openai:{model}")
        };
        let size = args
            .get("size")
            .and_then(serde_json::Value::as_str)
            .map(str::to_owned);
        let provider = self
            .resolver
            .resolve(ctx.tenant_id, ctx.space_id, ctx.user_id, &selector)
            .await
            .map_err(ToolError::Daemon)?;
        let upstream_model = lanting_provider::upstream_model_id(&selector).to_owned();
        let provider_name = selector.split(':').next().unwrap_or("openai");
        let mut video_urls = Vec::with_capacity(parsed.len());
        let mut scene_meta = Vec::with_capacity(parsed.len());
        for (index, (prompt, seconds)) in parsed.into_iter().enumerate() {
            let response = provider
                .generate_video(VideoRequest {
                    model: upstream_model.clone(),
                    prompt: prompt.clone(),
                    size: size.clone(),
                    seconds: Some(seconds),
                })
                .await
                .map_err(|err| {
                    ToolError::Daemon(format!("storyboard scene {} failed: {err}", index + 1))
                })?;
            let Some(video) = response.videos.into_iter().next() else {
                return Err(ToolError::Daemon(format!(
                    "storyboard scene {} returned no video",
                    index + 1
                )));
            };
            let url = self
                .publisher
                .publish(
                    ctx,
                    &video.mime,
                    &video.bytes,
                    provider_name,
                    video.provider_id.as_deref(),
                    &upstream_model,
                )
                .await?;
            video_urls.push(url);
            scene_meta.push(serde_json::json!({
                "index": index + 1,
                "provider_id": video.provider_id,
                "prompt": prompt,
                "seconds": seconds,
            }));
        }
        let count = video_urls.len();
        let content = serde_json::json!({
            "status": "storyboard",
            "count": count,
            "scenes": scene_meta,
        })
        .to_string();
        Ok(ToolOutput {
            content,
            is_error: false,
            image_urls: Vec::new(),
            video_urls,
            file_outputs: Vec::new(),
        })
    }
}

struct CachedTools {
    loaded_at: Instant,
    executor: Arc<dyn ToolExecutor>,
}

struct CachedCommandRules {
    loaded_at: Instant,
    rules: Arc<CommandRuleSet>,
}

struct CommandRuleLoader {
    computerd_url: String,
    http: reqwest::Client,
    cache: RwLock<HashMap<ComputerId, CachedCommandRules>>,
}

impl CommandRuleLoader {
    fn new(computerd_url: String) -> Self {
        let http = lanting_tools::computerd_client_builder()
            .timeout(Duration::from_secs(5))
            .build()
            .unwrap_or_else(|_| lanting_tools::computerd_client());
        Self {
            computerd_url,
            http,
            cache: RwLock::new(HashMap::new()),
        }
    }

    async fn load(&self, computer_id: ComputerId) -> Arc<CommandRuleSet> {
        {
            let cache = self.cache.read().await;
            if let Some(cached) = cache
                .get(&computer_id)
                .filter(|cached| cached.loaded_at.elapsed() < TOOL_CACHE_TTL)
            {
                return cached.rules.clone();
            }
        }
        let rules = Arc::new(self.fetch(computer_id).await);
        self.cache.write().await.insert(
            computer_id,
            CachedCommandRules {
                loaded_at: Instant::now(),
                rules: rules.clone(),
            },
        );
        rules
    }

    async fn fetch(&self, computer_id: ComputerId) -> CommandRuleSet {
        let base = self
            .computerd_url
            .replace("{computer_id}", &computer_id.to_string())
            .trim_end_matches('/')
            .to_owned();
        let response = match self
            .http
            .get(format!("{base}/fs"))
            .query(&[("path", ".codex/rules")])
            .send()
            .await
        {
            Ok(response) => response,
            Err(err) => {
                tracing::warn!(error = %err, "could not load command rules from computerd");
                return CommandRuleSet::default();
            }
        };
        if response.status() == reqwest::StatusCode::NOT_FOUND {
            return CommandRuleSet::default();
        }
        if !response.status().is_success() {
            tracing::warn!(
                status = %response.status(),
                "could not list workspace command rules"
            );
            return CommandRuleSet::default();
        }
        let listing = match response.json::<lanting_computerd::ops::FsListing>().await {
            Ok(listing) => listing,
            Err(err) => {
                tracing::warn!(error = %err, "invalid command rule directory response");
                return CommandRuleSet::default();
            }
        };
        let mut filenames = listing
            .entries
            .into_iter()
            .filter(|entry| {
                entry.kind == "file"
                    && entry.name.ends_with(".rules")
                    && !entry.name.is_empty()
                    && entry.name.len() <= 160
                    && !entry.name.contains('/')
                    && !entry.name.contains('\\')
                    && !entry.name.chars().any(char::is_control)
                    && !matches!(entry.name.as_str(), "." | "..")
                    && entry.size <= MAX_COMMAND_RULE_FILE_BYTES
            })
            .map(|entry| entry.name)
            .take(MAX_COMMAND_RULE_FILES)
            .collect::<Vec<_>>();
        filenames.sort();
        let mut rules = CommandRuleSet::default();
        let mut total_bytes = 0usize;
        for filename in filenames {
            let path = format!(".codex/rules/{filename}");
            let response = match self
                .http
                .get(format!("{base}/fs/read"))
                .query(&[("path", path.as_str())])
                .send()
                .await
            {
                Ok(response) if response.status().is_success() => response,
                Ok(response) => {
                    tracing::warn!(
                        path = %path,
                        status = %response.status(),
                        "could not read command rule file"
                    );
                    continue;
                }
                Err(err) => {
                    tracing::warn!(path = %path, error = %err, "could not read command rule file");
                    continue;
                }
            };
            let content = match response.json::<lanting_computerd::ops::FsContent>().await {
                Ok(content) => content,
                Err(err) => {
                    tracing::warn!(path = %path, error = %err, "invalid command rule file response");
                    continue;
                }
            };
            if content.content.len() > MAX_COMMAND_RULE_FILE_BYTES as usize {
                tracing::warn!(path = %path, "ignoring oversized command rule file");
                continue;
            }
            total_bytes = total_bytes.saturating_add(content.content.len());
            if total_bytes > MAX_COMMAND_RULES_TOTAL_BYTES {
                tracing::warn!("ignoring remaining command rule files after size limit");
                break;
            }
            match CommandRuleSet::parse(&filename, &content.content) {
                Ok(parsed) => rules.extend(parsed),
                Err(err) => {
                    tracing::warn!(path = %path, error = %err, "ignoring invalid command rule file")
                }
            }
        }
        rules
    }
}

fn command_rule_approval(
    base: ApprovalPolicy,
    command: &str,
    rules: &CommandRuleSet,
) -> ToolApproval {
    if rules.is_empty() || base == ApprovalPolicy::Deny {
        return ToolApproval {
            policy: base,
            reason: None,
        };
    }
    let baseline = match base {
        ApprovalPolicy::Auto => CommandRuleDecision::Allow,
        ApprovalPolicy::Ask => CommandRuleDecision::Prompt,
        ApprovalPolicy::Deny => CommandRuleDecision::Forbidden,
    };
    let evaluation = rules.evaluate(command, baseline);
    let policy = match evaluation.decision {
        CommandRuleDecision::Allow => ApprovalPolicy::Auto,
        CommandRuleDecision::Prompt => ApprovalPolicy::Ask,
        CommandRuleDecision::Forbidden => ApprovalPolicy::Deny,
    };
    let reason = (policy == ApprovalPolicy::Deny).then(|| {
        evaluation.reason.or_else(|| {
            evaluation
                .source
                .map(|source| format!("command is forbidden by {source}"))
        })
    });
    ToolApproval {
        policy,
        reason: reason.flatten(),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct ToolScopeKey {
    tenant_id: TenantId,
    space_id: SpaceId,
    user_id: Option<UserId>,
    agent_id: Option<AgentId>,
    run_id: RunId,
}

/// Resolves tools and the ready computer from each run's own space.
///
/// Tool construction can connect MCP servers and start stdio children, so the
/// result is cached briefly per space and acting user so OAuth-backed MCP
/// servers never share credentials between members. Computer selection is
/// intentionally not cached: a computer may be created, suspended or destroyed
/// between runs.
struct SpaceScopedTools {
    store: Store,
    model_resolver: Arc<ModelResolver>,
    computerd_url: String,
    provider_resolver: Arc<dyn ModelProviderResolver>,
    command_rules: Arc<CommandRuleLoader>,
    cache: RwLock<HashMap<ToolScopeKey, CachedTools>>,
}

impl SpaceScopedTools {
    fn new(
        store: Store,
        model_resolver: Arc<ModelResolver>,
        computerd_url: String,
        provider_resolver: Arc<dyn ModelProviderResolver>,
    ) -> Self {
        let command_rules = Arc::new(CommandRuleLoader::new(computerd_url.clone()));
        Self {
            store,
            model_resolver,
            computerd_url,
            provider_resolver,
            command_rules,
            cache: RwLock::new(HashMap::new()),
        }
    }

    async fn tools_for(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        user_id: Option<UserId>,
        agent_id: Option<AgentId>,
        run_id: RunId,
    ) -> Arc<dyn ToolExecutor> {
        let key = ToolScopeKey {
            tenant_id,
            space_id,
            user_id,
            agent_id,
            run_id,
        };
        let cached = {
            let cache = self.cache.read().await;
            cache
                .get(&key)
                .filter(|entry| entry.loaded_at.elapsed() < TOOL_CACHE_TTL)
                .map(|entry| entry.executor.clone())
        };
        if let Some(executor) = cached {
            return executor;
        }

        let executor = build_space_tool_executor(
            &self.store,
            self.model_resolver.clone(),
            &self.computerd_url,
            self.provider_resolver.clone(),
            key,
        )
        .await;
        let mut cache = self.cache.write().await;
        cache.retain(|_, entry| entry.loaded_at.elapsed() < TOOL_CACHE_TTL);
        cache.insert(
            key,
            CachedTools {
                loaded_at: Instant::now(),
                executor: executor.clone(),
            },
        );
        executor
    }
}

#[async_trait::async_trait]
impl ToolExecutor for SpaceScopedTools {
    fn specs(&self) -> Vec<ToolSpec> {
        Vec::new()
    }

    fn approval(&self, _name: &str) -> ApprovalPolicy {
        ApprovalPolicy::Deny
    }

    async fn context_for(&self, mut ctx: ToolContext) -> ToolContext {
        if ctx.workspace_root.is_some() && local_computer_enabled() {
            ctx.computer_id = Some(local_computer_id());
        } else if ctx.computer_id.is_none() {
            ctx.computer_id =
                find_attached_computer(&self.store, ctx.tenant_id, ctx.space_id).await;
        }
        ctx
    }

    async fn validate_context(&self, ctx: &ToolContext) -> Result<(), String> {
        if ctx.workspace_root.is_some() && !self.computerd_url.contains("/local-executor/proxy/") {
            return Err(
                "local_executor_offline: configure and open the paired desktop executor".to_owned(),
            );
        }
        let Some(root) = ctx.workspace_root.as_deref() else {
            return Ok(());
        };
        if !local_computer_enabled() {
            return Err(
                "this project is bound to a local folder, but the local computer is disabled"
                    .to_owned(),
            );
        }
        let computer = ctx.computer_id.ok_or_else(|| {
            "the local computer is unavailable for this project folder".to_owned()
        })?;
        if computer != local_computer_id() {
            return Err("the project folder can only run on the local computer".to_owned());
        }
        let base = self
            .computerd_url
            .replace("{computer_id}", &computer.to_string());
        let response = lanting_tools::computerd_client()
            .get(format!("{}/fs", base.trim_end_matches('/')))
            .query(&[("path", root)])
            .send()
            .await
            .map_err(|error| format!("could not validate the project folder: {error}"))?;
        if !response.status().is_success() {
            return Err(
                "the project folder does not exist or is outside the local computer workspace"
                    .to_owned(),
            );
        }
        Ok(())
    }

    async fn specs_for(&self, ctx: &ToolContext) -> Vec<ToolSpec> {
        self.tools_for(
            ctx.tenant_id,
            ctx.space_id,
            ctx.user_id,
            ctx.agent_id,
            ctx.run_id,
        )
        .await
        .specs()
    }

    async fn approval_for(&self, ctx: &ToolContext, name: &str) -> ApprovalPolicy {
        self.tools_for(
            ctx.tenant_id,
            ctx.space_id,
            ctx.user_id,
            ctx.agent_id,
            ctx.run_id,
        )
        .await
        .approval(name)
    }

    async fn approval_for_call(
        &self,
        ctx: &ToolContext,
        name: &str,
        args: &serde_json::Value,
    ) -> ToolApproval {
        let base = self
            .tools_for(
                ctx.tenant_id,
                ctx.space_id,
                ctx.user_id,
                ctx.agent_id,
                ctx.run_id,
            )
            .await
            .approval(name);
        if name != "computer_exec" || base == ApprovalPolicy::Deny {
            return ToolApproval {
                policy: base,
                reason: None,
            };
        }
        let (Some(computer_id), Some(command)) = (
            ctx.computer_id,
            args.get("command").and_then(serde_json::Value::as_str),
        ) else {
            return ToolApproval {
                policy: base,
                reason: None,
            };
        };
        let rules = self.command_rules.load(computer_id).await;
        command_rule_approval(base, command, &rules)
    }

    async fn execute(
        &self,
        ctx: &ToolContext,
        name: &str,
        args: serde_json::Value,
    ) -> Result<ToolOutput, ToolError> {
        self.tools_for(
            ctx.tenant_id,
            ctx.space_id,
            ctx.user_id,
            ctx.agent_id,
            ctx.run_id,
        )
        .await
        .execute(ctx, name, args)
        .await
    }
}

#[derive(Clone)]
struct HookMcpServer {
    name: String,
    client: Arc<dyn McpClient>,
    allowed_tools: Vec<String>,
}

struct ComputerProjectDocs {
    store: Store,
    computerd_url: String,
    http: reqwest::Client,
    fallback_filenames: Vec<String>,
    max_bytes: usize,
}

impl ComputerProjectDocs {
    fn new(store: Store, computerd_url: String) -> Self {
        let fallback_filenames = parse_project_doc_filenames(
            std::env::var(ENV_PROJECT_DOC_FALLBACK_FILENAMES)
                .ok()
                .as_deref(),
        );
        let max_bytes = std::env::var(ENV_PROJECT_DOC_MAX_BYTES)
            .ok()
            .and_then(|value| value.trim().parse::<usize>().ok())
            .filter(|value| (1..=MAX_PROJECT_DOC_MAX_BYTES).contains(value))
            .unwrap_or(DEFAULT_PROJECT_DOC_MAX_BYTES);
        let http = lanting_tools::computerd_client_builder()
            .timeout(Duration::from_secs(5))
            .build()
            .unwrap_or_else(|_| lanting_tools::computerd_client());
        Self {
            store,
            computerd_url,
            http,
            fallback_filenames,
            max_bytes,
        }
    }
}

#[async_trait::async_trait]
impl ProjectDocProvider for ComputerProjectDocs {
    async fn load(&self, context: &ProjectDocContext) -> Result<Vec<ProjectDoc>, String> {
        let computer_id = if context.workspace_root.is_some() && local_computer_enabled() {
            Some(local_computer_id())
        } else {
            find_attached_computer(&self.store, context.tenant_id, context.space_id).await
        };
        let Some(computer_id) = computer_id else {
            return Ok(Vec::new());
        };
        let base = self
            .computerd_url
            .replace("{computer_id}", &computer_id.to_string())
            .trim_end_matches('/')
            .to_owned();
        let filenames = project_doc_filenames(&self.fallback_filenames);
        let filenames: Vec<String> = filenames
            .into_iter()
            .map(|filename| match context.workspace_root.as_deref() {
                Some(root) => format!("{}/{}", root.trim_end_matches(['/', '\\']), filename),
                None => filename,
            })
            .collect();
        Ok(
            fetch_project_doc(&self.http, &base, &filenames, self.max_bytes)
                .await
                .into_iter()
                .collect(),
        )
    }
}

fn project_doc_filenames(fallback: &[String]) -> Vec<String> {
    let mut filenames = vec!["AGENTS.override.md".to_owned(), "AGENTS.md".to_owned()];
    for filename in fallback {
        if !filenames.iter().any(|existing| existing == filename) {
            filenames.push(filename.clone());
        }
    }
    filenames
}

fn parse_project_doc_filenames(raw: Option<&str>) -> Vec<String> {
    let mut filenames = Vec::new();
    for value in raw.unwrap_or_default().split(',') {
        let filename = value.trim();
        if filename.is_empty()
            || filename.len() > 120
            || filename.contains('/')
            || filename.contains('\\')
            || filename.chars().any(char::is_control)
            || matches!(filename, "." | "..")
        {
            continue;
        }
        if filenames.iter().any(|existing| existing == filename) {
            continue;
        }
        filenames.push(filename.to_owned());
        if filenames.len() == 16 {
            break;
        }
    }
    filenames
}

async fn fetch_project_doc(
    http: &reqwest::Client,
    base: &str,
    filenames: &[String],
    max_bytes: usize,
) -> Option<ProjectDoc> {
    for filename in filenames {
        let response = match http
            .get(format!("{base}/fs/read"))
            .query(&[("path", filename.as_str())])
            .send()
            .await
        {
            Ok(response) => response,
            Err(err) => {
                tracing::warn!(error = %err, "could not load repository guidance from computerd");
                return None;
            }
        };
        if response.status() == reqwest::StatusCode::NOT_FOUND {
            continue;
        }
        if !response.status().is_success() {
            tracing::warn!(
                path = %filename,
                status = %response.status(),
                "could not read repository guidance"
            );
            continue;
        }
        let content = match response.json::<lanting_computerd::ops::FsContent>().await {
            Ok(content) => content,
            Err(err) => {
                tracing::warn!(path = %filename, error = %err, "invalid repository guidance response");
                continue;
            }
        };
        let text = content.content.trim();
        if text.is_empty() {
            continue;
        }
        return Some(ProjectDoc {
            path: if content.path.trim().is_empty() {
                filename.clone()
            } else {
                content.path
            },
            content: truncate_utf8_bytes(text, max_bytes),
        });
    }
    None
}

fn truncate_utf8_bytes(value: &str, max_bytes: usize) -> String {
    if value.len() <= max_bytes {
        return value.to_owned();
    }
    let mut end = max_bytes;
    while !value.is_char_boundary(end) {
        end -= 1;
    }
    value[..end].to_owned()
}

struct WorkspaceHooks {
    store: Store,
    computerd_url: String,
    http: reqwest::Client,
}

impl WorkspaceHooks {
    fn new(store: Store, computerd_url: String) -> Self {
        Self {
            store,
            computerd_url,
            http: lanting_tools::computerd_client(),
        }
    }
}

#[async_trait::async_trait]
impl HookExecutor for WorkspaceHooks {
    async fn run(&self, context: HookContext) -> HookResult {
        let mut tx = match self.store.begin_tenant(context.tenant_id).await {
            Ok(tx) => tx,
            Err(err) => {
                return HookResult {
                    failures: vec![format!("could not load hooks: {err}")],
                    ..HookResult::default()
                };
            }
        };
        let configured =
            match hooks::list_enabled_for_event(&mut tx, context.space_id, context.event.as_str())
                .await
            {
                Ok(rows) => rows,
                Err(err) => {
                    return HookResult {
                        failures: vec![format!("could not load hooks: {err}")],
                        ..HookResult::default()
                    };
                }
            };
        let _ = tx.commit().await;
        if configured.is_empty() {
            return HookResult::default();
        }
        let servers = if configured
            .iter()
            .any(|hook| hook.handler_type == "mcp_tool")
        {
            match load_persisted_mcp_servers(
                &self.store,
                context.tenant_id,
                context.space_id,
                context.user_id,
                None,
                &HashMap::new(),
            )
            .await
            {
                Ok(servers) => servers
                    .into_iter()
                    .map(|(name, client, allowed_tools, _)| HookMcpServer {
                        name,
                        client,
                        allowed_tools,
                    })
                    .collect::<Vec<_>>(),
                Err(err) => {
                    return HookResult {
                        failures: vec![format!("could not load MCP servers for hooks: {err}")],
                        ..HookResult::default()
                    };
                }
            }
        } else {
            Vec::new()
        };
        let payload = hook_payload(&context);
        let computerd_url = self.computerd_url.clone();
        let http = self.http.clone();
        let futures =
            configured.into_iter().map(|hook| {
                let servers = servers.clone();
                let payload = payload.clone();
                let context = context.clone();
                let computerd_url = computerd_url.clone();
                let http = http.clone();
                async move {
                    execute_hook(&hook, &servers, &payload, &context, &computerd_url, &http).await
                }
            });
        let mut merged = HookResult::default();
        for result in join_all(futures).await {
            merged.merge(result);
        }
        merged
    }
}

async fn execute_hook(
    hook: &lanting_store::AgentHookRow,
    servers: &[HookMcpServer],
    payload: &serde_json::Value,
    context: &HookContext,
    computerd_url: &str,
    http: &reqwest::Client,
) -> HookResult {
    match hook.handler_type.as_str() {
        "mcp_tool" => execute_mcp_hook(hook, servers, payload, context).await,
        "command" => execute_command_hook(hook, payload, context, computerd_url, http).await,
        other => HookResult {
            failures: vec![format!(
                "hook {} has unknown handler type {other}",
                hook.name
            )],
            ..HookResult::default()
        },
    }
}

async fn execute_mcp_hook(
    hook: &lanting_store::AgentHookRow,
    servers: &[HookMcpServer],
    payload: &serde_json::Value,
    context: &HookContext,
) -> HookResult {
    if !hook_matches(hook, context) {
        return HookResult::default();
    }
    let Some(server_name) = hook.server_name.as_deref() else {
        return HookResult {
            failures: vec![format!("hook {} is missing server_name", hook.name)],
            ..HookResult::default()
        };
    };
    let Some(tool_name) = hook.tool_name.as_deref() else {
        return HookResult {
            failures: vec![format!("hook {} is missing tool_name", hook.name)],
            ..HookResult::default()
        };
    };
    let Some(server) = servers.iter().find(|server| server.name == server_name) else {
        return HookResult {
            failures: vec![format!(
                "hook {} references unavailable MCP server {}",
                hook.name, server_name
            )],
            ..HookResult::default()
        };
    };
    if !server.allowed_tools.is_empty()
        && !server.allowed_tools.iter().any(|tool| tool == tool_name)
    {
        return HookResult {
            failures: vec![format!(
                "hook {} tool {} is not in the MCP server allowlist",
                hook.name, tool_name
            )],
            ..HookResult::default()
        };
    }
    let arguments = expand_hook_template(&hook.input_template, payload);
    let request = server.client.request(
        "tools/call",
        serde_json::json!({"name": tool_name, "arguments": arguments}),
    );
    match tokio::time::timeout(
        Duration::from_secs(hook.timeout_secs.max(1) as u64),
        request,
    )
    .await
    {
        Ok(Ok(result)) => hook_result_from_mcp(context.event, result),
        Ok(Err(err)) => HookResult {
            failures: vec![format!("hook {} failed: {err}", hook.name)],
            ..HookResult::default()
        },
        Err(_) => HookResult {
            failures: vec![format!(
                "hook {} timed out after {}s",
                hook.name, hook.timeout_secs
            )],
            ..HookResult::default()
        },
    }
}

async fn execute_command_hook(
    hook: &lanting_store::AgentHookRow,
    payload: &serde_json::Value,
    context: &HookContext,
    computerd_url: &str,
    http: &reqwest::Client,
) -> HookResult {
    if !hook_matches(hook, context) {
        return HookResult::default();
    }
    let Some(command) = hook
        .command
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    else {
        return HookResult {
            failures: vec![format!("command hook {} has no command", hook.name)],
            ..HookResult::default()
        };
    };
    let Some(computer_id) = context.computer_id else {
        return HookResult {
            failures: vec![format!(
                "command hook {} requires an attached cloud computer",
                hook.name
            )],
            ..HookResult::default()
        };
    };
    let base = computerd_url
        .replace("{computer_id}", &computer_id.to_string())
        .trim_end_matches('/')
        .to_owned();
    let timeout_ms = u64::try_from(hook.timeout_secs.max(1))
        .unwrap_or(600)
        .saturating_mul(1000)
        .min(600_000);
    let timeout = Duration::from_secs(
        u64::try_from(hook.timeout_secs.max(1))
            .unwrap_or(600)
            .min(600),
    );
    let request = async {
        let response = http
            .post(format!("{base}/exec"))
            .json(&lanting_computerd::ops::ExecRequest {
                command: command.to_owned(),
                cwd: None,
                timeout_ms: Some(timeout_ms),
                stdin: Some(payload.to_string()),
            })
            .send()
            .await
            .map_err(|err| format!("failed: {err}"))?;
        let status = response.status();
        if !status.is_success() {
            let body = response.text().await.unwrap_or_default();
            return Err(format!(
                "failed to start ({status}): {}",
                body.chars().take(300).collect::<String>()
            ));
        }
        response
            .json::<lanting_computerd::ops::ExecResponse>()
            .await
            .map_err(|err| format!("returned an invalid response: {err}"))
    };
    let result = match tokio::time::timeout(timeout, request).await {
        Ok(Ok(result)) => result,
        Ok(Err(detail)) => {
            return HookResult {
                failures: vec![format!("command hook {} {detail}", hook.name)],
                ..HookResult::default()
            };
        }
        Err(_) => {
            return HookResult {
                failures: vec![format!(
                    "command hook {} timed out after {}s",
                    hook.name, hook.timeout_secs
                )],
                ..HookResult::default()
            };
        }
    };
    match result.exit_code {
        Some(0) => {
            let stdout = result.stdout.trim();
            if stdout.is_empty() {
                HookResult::default()
            } else {
                match serde_json::from_str::<serde_json::Value>(stdout) {
                    Ok(value) => parse_hook_output(context.event, value),
                    Err(_) => parse_hook_plain_text(context.event, stdout),
                }
            }
        }
        Some(2) => HookResult {
            blocked: true,
            reason: Some(result.stderr.trim().chars().take(2000).collect::<String>())
                .filter(|reason| !reason.is_empty())
                .or_else(|| Some(format!("command hook {} blocked the action", hook.name))),
            ..HookResult::default()
        },
        code => HookResult {
            failures: vec![format!(
                "command hook {} exited with {:?}: {}",
                hook.name,
                code,
                result.stderr.trim().chars().take(500).collect::<String>()
            )],
            ..HookResult::default()
        },
    }
}

fn hook_matches(hook: &lanting_store::AgentHookRow, context: &HookContext) -> bool {
    if hook.matcher.trim().is_empty()
        || matches!(context.event, HookEvent::UserPromptSubmit | HookEvent::Stop)
    {
        return true;
    }
    let matcher = match Regex::new(&hook.matcher) {
        Ok(matcher) => matcher,
        Err(_) => return false,
    };
    match context.event {
        HookEvent::SessionStart => matcher.is_match("startup"),
        HookEvent::PreToolUse | HookEvent::PostToolUse => {
            let Some(tool) = context.tool_name.as_deref() else {
                return false;
            };
            matcher.is_match(tool)
                || hook_tool_aliases(tool)
                    .iter()
                    .any(|alias| matcher.is_match(alias))
        }
        HookEvent::UserPromptSubmit | HookEvent::Stop => true,
    }
}

fn hook_tool_aliases(tool: &str) -> Vec<&'static str> {
    match tool {
        "computer_exec" => vec!["Bash"],
        "computer_fs" => vec!["apply_patch", "Edit", "Write"],
        "spawn_agent" => vec!["Agent"],
        _ => Vec::new(),
    }
}

fn hook_payload(context: &HookContext) -> serde_json::Value {
    let mut payload = serde_json::Map::new();
    payload.insert(
        "session_id".to_owned(),
        serde_json::json!(context.session_id.to_string()),
    );
    payload.insert("transcript_path".to_owned(), serde_json::Value::Null);
    payload.insert("cwd".to_owned(), serde_json::Value::Null);
    payload.insert(
        "hook_event_name".to_owned(),
        serde_json::json!(context.event.as_str()),
    );
    payload.insert("model".to_owned(), serde_json::json!(context.model));
    payload.insert(
        "turn_id".to_owned(),
        serde_json::json!(context.run_id.to_string()),
    );
    payload.insert("permission_mode".to_owned(), serde_json::json!("default"));
    if context.event == HookEvent::SessionStart {
        payload.insert("source".to_owned(), serde_json::json!("startup"));
    }
    if let Some(prompt) = &context.prompt {
        payload.insert("prompt".to_owned(), serde_json::json!(prompt));
    }
    if let Some(tool_name) = &context.tool_name {
        payload.insert("tool_name".to_owned(), serde_json::json!(tool_name));
    }
    if let Some(tool_call_id) = &context.tool_call_id {
        payload.insert("tool_use_id".to_owned(), serde_json::json!(tool_call_id));
    }
    if let Some(tool_input) = &context.tool_input {
        payload.insert("tool_input".to_owned(), tool_input.clone());
    }
    if let Some(tool_response) = &context.tool_response {
        payload.insert("tool_response".to_owned(), tool_response.clone());
    }
    if let Some(message) = &context.last_assistant_message {
        payload.insert(
            "last_assistant_message".to_owned(),
            serde_json::json!(message),
        );
    }
    if context.event == HookEvent::Stop {
        payload.insert(
            "stop_hook_active".to_owned(),
            serde_json::json!(context.stop_hook_active),
        );
    }
    serde_json::Value::Object(payload)
}

fn expand_hook_template(
    template: &serde_json::Value,
    payload: &serde_json::Value,
) -> serde_json::Value {
    match template {
        serde_json::Value::Object(map) => serde_json::Value::Object(
            map.iter()
                .map(|(key, value)| (key.clone(), expand_hook_template(value, payload)))
                .collect(),
        ),
        serde_json::Value::Array(items) => serde_json::Value::Array(
            items
                .iter()
                .map(|value| expand_hook_template(value, payload))
                .collect(),
        ),
        serde_json::Value::String(value) => expand_hook_string(value, payload),
        other => other.clone(),
    }
}

fn expand_hook_string(value: &str, payload: &serde_json::Value) -> serde_json::Value {
    if let Some(path) = value
        .strip_prefix("${")
        .and_then(|value| value.strip_suffix('}'))
        .filter(|path| !path.contains('}'))
    {
        return lookup_hook_field(payload, path)
            .cloned()
            .unwrap_or(serde_json::Value::Null);
    }
    let mut expanded = String::new();
    let mut rest = value;
    while let Some(start) = rest.find("${") {
        expanded.push_str(&rest[..start]);
        let after = &rest[start + 2..];
        let Some(end) = after.find('}') else {
            expanded.push_str(&rest[start..]);
            return serde_json::Value::String(expanded);
        };
        let path = &after[..end];
        match lookup_hook_field(payload, path) {
            Some(serde_json::Value::String(text)) => expanded.push_str(text),
            Some(serde_json::Value::Null) | None => {}
            Some(other) => expanded.push_str(&other.to_string()),
        }
        rest = &after[end + 1..];
    }
    expanded.push_str(rest);
    serde_json::Value::String(expanded)
}

fn lookup_hook_field<'a>(
    payload: &'a serde_json::Value,
    path: &str,
) -> Option<&'a serde_json::Value> {
    let mut current = payload;
    for segment in path.split('.').filter(|segment| !segment.is_empty()) {
        current = if let Ok(index) = segment.parse::<usize>() {
            current.get(index)?
        } else {
            current.get(segment)?
        };
    }
    Some(current)
}

fn hook_result_from_mcp(event: HookEvent, result: serde_json::Value) -> HookResult {
    if result.get("isError").and_then(serde_json::Value::as_bool) == Some(true) {
        return HookResult {
            failures: vec![format!(
                "MCP hook tool returned isError: {}",
                mcp_text_content(&result)
            )],
            ..HookResult::default()
        };
    }
    if let Some(structured) = result
        .get("structuredContent")
        .filter(|value| !value.is_null())
    {
        return parse_hook_output(event, structured.clone());
    }
    let text = mcp_text_content(&result);
    if !text.trim().is_empty() {
        return match serde_json::from_str::<serde_json::Value>(text.trim()) {
            Ok(value) => parse_hook_output(event, value),
            Err(_) => parse_hook_plain_text(event, text.trim()),
        };
    }
    if result.get("content").is_some() {
        HookResult::default()
    } else {
        parse_hook_output(event, result)
    }
}

fn mcp_text_content(result: &serde_json::Value) -> String {
    result
        .get("content")
        .and_then(serde_json::Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter(|item| item.get("type").and_then(serde_json::Value::as_str) == Some("text"))
                .filter_map(|item| item.get("text").and_then(serde_json::Value::as_str))
                .collect::<Vec<_>>()
                .join("\n")
        })
        .unwrap_or_default()
}

fn parse_hook_output(event: HookEvent, value: serde_json::Value) -> HookResult {
    match value {
        serde_json::Value::Object(map) => parse_hook_json(event, &map),
        serde_json::Value::String(text) => parse_hook_plain_text(event, &text),
        _ => HookResult {
            failures: vec!["hook output must be a JSON object or text".to_owned()],
            ..HookResult::default()
        },
    }
}

fn parse_hook_plain_text(event: HookEvent, text: &str) -> HookResult {
    if text.trim().is_empty() {
        return HookResult::default();
    }
    match event {
        HookEvent::SessionStart | HookEvent::UserPromptSubmit => HookResult {
            additional_context: vec![text.trim().to_owned()],
            ..HookResult::default()
        },
        HookEvent::Stop => HookResult {
            failures: vec!["Stop hook output must be valid JSON".to_owned()],
            ..HookResult::default()
        },
        HookEvent::PreToolUse | HookEvent::PostToolUse => HookResult::default(),
    }
}

fn parse_hook_json(
    _event: HookEvent,
    map: &serde_json::Map<String, serde_json::Value>,
) -> HookResult {
    let mut result = HookResult::default();
    if let Some(message) = map.get("systemMessage").and_then(serde_json::Value::as_str) {
        result.system_messages.push(message.to_owned());
    }
    if map.get("continue").and_then(serde_json::Value::as_bool) == Some(false) {
        result.stop = true;
    }
    if let Some(reason) = map
        .get("stopReason")
        .or_else(|| map.get("reason"))
        .and_then(serde_json::Value::as_str)
    {
        result.reason = Some(reason.to_owned());
    }
    if map.get("decision").and_then(serde_json::Value::as_str) == Some("block") {
        result.blocked = true;
        if result.reason.is_none() {
            result.reason = Some("blocked by managed hook".to_owned());
        }
    }
    if let Some(specific) = map
        .get("hookSpecificOutput")
        .and_then(serde_json::Value::as_object)
    {
        if let Some(context) = specific
            .get("additionalContext")
            .and_then(serde_json::Value::as_str)
            .filter(|value| !value.trim().is_empty())
        {
            result.additional_context.push(context.to_owned());
        }
        if specific
            .get("permissionDecision")
            .and_then(serde_json::Value::as_str)
            == Some("deny")
        {
            result.blocked = true;
            result.reason = specific
                .get("permissionDecisionReason")
                .and_then(serde_json::Value::as_str)
                .map(str::to_owned)
                .or(result.reason);
        }
        if specific
            .get("permissionDecision")
            .and_then(serde_json::Value::as_str)
            == Some("allow")
            && let Some(updated) = specific.get("updatedInput")
        {
            result.updated_input = Some(updated.clone());
        }
        if let Some(decision) = specific
            .get("decision")
            .and_then(serde_json::Value::as_object)
            && decision.get("behavior").and_then(serde_json::Value::as_str) == Some("deny")
        {
            result.blocked = true;
            result.reason = decision
                .get("message")
                .and_then(serde_json::Value::as_str)
                .map(str::to_owned)
                .or(result.reason);
        }
    }
    result
}

async fn load_run_mcp_accounts(
    store: &Store,
    tenant_id: TenantId,
    run_id: RunId,
) -> HashMap<McpServerId, uuid::Uuid> {
    let mut tx = match store.begin_tenant(tenant_id).await {
        Ok(tx) => tx,
        Err(err) => {
            tracing::warn!(error = %err, "could not load MCP account overrides");
            return HashMap::new();
        }
    };
    let run = match runs::get(&mut tx, run_id).await {
        Ok(run) => run,
        Err(err) => {
            tracing::warn!(error = %err, "could not load run budget for MCP accounts");
            return HashMap::new();
        }
    };
    let _ = tx.commit().await;
    run.budget
        .get("mcp_accounts")
        .and_then(serde_json::Value::as_object)
        .map(|selections| {
            selections
                .iter()
                .filter_map(|(server_id, connection_id)| {
                    let server_id = server_id.parse::<McpServerId>().ok()?;
                    let connection_id = connection_id.as_str()?.parse::<uuid::Uuid>().ok()?;
                    Some((server_id, connection_id))
                })
                .collect()
        })
        .unwrap_or_default()
}

async fn build_space_tool_executor(
    store: &Store,
    model_resolver: Arc<ModelResolver>,
    computerd_url: &str,
    provider_resolver: Arc<dyn ModelProviderResolver>,
    scope: ToolScopeKey,
) -> Arc<dyn ToolExecutor> {
    let ToolScopeKey {
        tenant_id,
        space_id,
        user_id,
        agent_id,
        run_id,
    } = scope;
    let mcp_accounts = load_run_mcp_accounts(store, tenant_id, run_id).await;
    let github_connection = match user_id {
        Some(user_id) => load_github_token(store, tenant_id, space_id, user_id).await,
        None => None,
    };
    let mut skills = load_persisted_skills(store, tenant_id, space_id).await;
    let mut local = ToolRegistry::new()
        .with_computer_tools(computerd_url)
        .with_team_tools(store.clone())
        .with_artifacts(store.clone())
        .with_plan_goal_tools(store.clone())
        .with_chat_tools(store.clone())
        .with_task_tools(store.clone())
        .with_memory_tools(store.clone(), Some(model_resolver.clone()))
        .with_knowledge_search(store.clone(), Some(model_resolver))
        .with_web_tools_from_env()
        .register(Arc::new(ImageGenerateTool::new(provider_resolver.clone())))
        .register(Arc::new(EditImageTool::new(
            provider_resolver.clone(),
            store.clone(),
        )))
        .register(Arc::new(VideoGenerateTool::new(
            provider_resolver.clone(),
            store.clone(),
        )))
        .register(Arc::new(RemixVideoTool::new(
            provider_resolver.clone(),
            store.clone(),
        )))
        .register(Arc::new(VideoStoryboardTool::new(
            provider_resolver,
            store.clone(),
        )));
    if let Some((token, api_base_url)) = github_connection {
        local = local.with_github_tools(token, api_base_url);
    }
    if let Some(object_store) = S3Store::from_env() {
        local = local.register(Arc::new(FilePublishTool::new(
            store.clone(),
            object_store,
            computerd_url.to_owned(),
        )));
    }
    if let Some(agent_id) = agent_id {
        let loaded = match store.begin_tenant(tenant_id).await {
            Ok(mut tx) => {
                let agent = match agents::get(&mut tx, agent_id).await {
                    Ok(agent) if agent.space_id == space_id => Some(agent),
                    Ok(_) => None,
                    Err(err) => {
                        tracing::warn!(agent_id = %agent_id, error = %err, "could not load Agent actions");
                        None
                    }
                };
                let oauth_tokens = match (agent.as_ref(), user_id) {
                    (Some(_), Some(user_id)) => {
                        agent_actions::list_agent_action_oauth_for_agent(&mut tx, agent_id, user_id)
                            .await
                            .unwrap_or_else(|err| {
                                tracing::warn!(
                                    agent_id = %agent_id,
                                    error = %err,
                                    "could not load Agent Action OAuth tokens"
                                );
                                HashMap::new()
                            })
                    }
                    _ => HashMap::new(),
                };
                let _ = tx.commit().await;
                agent.map(|agent| (agent, oauth_tokens))
            }
            Err(err) => {
                tracing::warn!(error = %err, "could not open a transaction for Agent actions");
                None
            }
        };
        if let Some((agent, oauth_tokens)) = loaded {
            let cipher = Cipher::from_env().ok();
            for action in StoredAgentAction::parse_list(&agent.actions) {
                let secret = if action.auth_type
                    == lanting_store::agent_actions::AgentActionAuthType::OAuth
                {
                    let Some(user_id) = user_id else {
                        tracing::debug!(
                            agent_id = %agent_id,
                            action = %action.name,
                            "skipping OAuth Agent Action because the run has no user"
                        );
                        continue;
                    };
                    let Some(user_oauth) = oauth_tokens.get(&action.name) else {
                        tracing::debug!(
                            agent_id = %agent_id,
                            action = %action.name,
                            user_id = %user_id,
                            "skipping OAuth Agent Action because this user has not connected it"
                        );
                        continue;
                    };
                    match load_agent_action_oauth_token(
                        store,
                        tenant_id,
                        agent_id,
                        user_id,
                        &action,
                        user_oauth,
                        cipher.as_ref(),
                    )
                    .await
                    {
                        Some(token) => Some(token),
                        None => {
                            tracing::debug!(
                                agent_id = %agent_id,
                                action = %action.name,
                                user_id = %user_id,
                                "skipping OAuth Agent Action without a usable token"
                            );
                            continue;
                        }
                    }
                } else {
                    match decrypt_agent_action_secret(cipher.as_ref(), &action) {
                        Ok(secret) => secret,
                        Err(err) => {
                            tracing::warn!(
                                agent_id = %agent_id,
                                action = %action.name,
                                error = %err,
                                "skipping Agent action with unreadable credentials"
                            );
                            continue;
                        }
                    }
                };
                match HttpActionTool::new(action.clone(), secret) {
                    Ok(tool) => {
                        local = local.register(Arc::new(tool));
                    }
                    Err(err) => {
                        tracing::warn!(
                            agent_id = %agent_id,
                            action = %action.name,
                            error = %err,
                            "skipping invalid Agent action"
                        );
                    }
                }
            }
        }
    }
    let local = if let Ok(directory) = std::env::var("LANTING_SKILLS_DIR") {
        match skills.import_repository(directory.trim()) {
            Ok(count) => {
                tracing::info!(count, "loaded skills");
                local.with_skill_files(Arc::new(skills), computerd_url.to_owned())
            }
            Err(err) => {
                tracing::warn!(error = %err, "could not import skills directory");
                local
            }
        }
    } else if skills.is_empty() {
        local
    } else {
        local.with_skill_files(Arc::new(skills), computerd_url.to_owned())
    };
    build_tool_executor(
        Arc::new(local),
        store,
        tenant_id,
        space_id,
        user_id,
        agent_id,
        &mcp_accounts,
    )
    .await
}

async fn load_github_token(
    store: &Store,
    tenant_id: TenantId,
    space_id: SpaceId,
    user_id: UserId,
) -> Option<(String, String)> {
    let mut tx = match store.begin_tenant(tenant_id).await {
        Ok(tx) => tx,
        Err(err) => {
            tracing::warn!(error = %err, "could not load GitHub connection");
            return None;
        }
    };
    let secret = match github_connections::get_secret(&mut tx, space_id, user_id).await {
        Ok(secret) => secret,
        Err(err) => {
            tracing::warn!(error = %err, "could not load GitHub connection secret");
            return None;
        }
    };
    let _ = tx.commit().await;
    let secret = secret?;
    let cipher = match Cipher::from_env() {
        Ok(cipher) => cipher,
        Err(err) => {
            tracing::warn!(error = %err, "GitHub connection cannot be decrypted");
            return None;
        }
    };
    let plaintext = match cipher.decrypt(&secret.ciphertext, &secret.nonce) {
        Ok(plaintext) => plaintext,
        Err(err) => {
            tracing::warn!(
                login = %secret.login,
                error = %err,
                "could not decrypt GitHub token"
            );
            return None;
        }
    };
    match String::from_utf8(plaintext) {
        Ok(token) if !token.trim().is_empty() => Some((token, secret.base_url)),
        Ok(_) => None,
        Err(_) => {
            tracing::warn!(login = %secret.login, "GitHub token is not valid UTF-8");
            None
        }
    }
}

fn decrypt_agent_action_secret(
    cipher: Option<&Cipher>,
    action: &StoredAgentAction,
) -> Result<Option<String>, String> {
    match (
        action.secret_ciphertext.as_deref(),
        action.secret_nonce.as_deref(),
    ) {
        (None, None) => Ok(None),
        (Some(ciphertext), Some(nonce)) => {
            let cipher = cipher.ok_or_else(|| {
                "LANTING_MASTER_KEY is required to decrypt Agent Action credentials".to_owned()
            })?;
            let ciphertext = base64::engine::general_purpose::URL_SAFE_NO_PAD
                .decode(ciphertext)
                .map_err(|err| err.to_string())?;
            let nonce = base64::engine::general_purpose::URL_SAFE_NO_PAD
                .decode(nonce)
                .map_err(|err| err.to_string())?;
            let plaintext = cipher
                .decrypt(&ciphertext, &nonce)
                .map_err(|err| err.to_string())?;
            String::from_utf8(plaintext)
                .map(Some)
                .map_err(|err| err.to_string())
        }
        _ => Err("Agent Action secret ciphertext and nonce are incomplete".to_owned()),
    }
}

#[derive(Debug, Deserialize)]
struct McpServerConfig {
    name: String,
    url: String,
    #[serde(default)]
    bearer: Option<String>,
}

async fn build_tool_executor(
    local: Arc<ToolRegistry>,
    store: &Store,
    tenant_id: TenantId,
    space_id: SpaceId,
    user_id: Option<UserId>,
    agent_id: Option<AgentId>,
    mcp_accounts: &HashMap<McpServerId, uuid::Uuid>,
) -> Arc<dyn ToolExecutor> {
    let mut executors: Vec<Arc<dyn ToolExecutor>> = vec![local];
    let persisted = match load_persisted_mcp_servers(
        store,
        tenant_id,
        space_id,
        user_id,
        agent_id,
        mcp_accounts,
    )
    .await
    {
        Ok(servers) => servers,
        Err(err) => {
            tracing::warn!(error = %err, "could not load persisted MCP servers");
            Vec::new()
        }
    };
    for (name, client, allowed_tools, approval) in persisted {
        let set = Arc::new(McpToolset::new(name, client).with_policy(allowed_tools, approval));
        match set.warm().await {
            Ok(()) => {
                let count = set.tools().await.map(|tools| tools.len()).unwrap_or(0);
                tracing::info!(server = %set.specs().len(), count, "connected MCP server");
                executors.push(set);
            }
            Err(err) => tracing::warn!(error = %err, "could not load MCP tools"),
        }
    }
    if let Ok(raw) = std::env::var("LANTING_MCP_SERVERS") {
        let servers: Vec<McpServerConfig> = match serde_json::from_str(&raw) {
            Ok(servers) => servers,
            Err(err) => {
                tracing::warn!(error = %err, "ignoring invalid LANTING_MCP_SERVERS JSON");
                Vec::new()
            }
        };
        for server in servers {
            let client = Arc::new(HttpMcpClient::new(server.url, server.bearer));
            let set = Arc::new(McpToolset::new(server.name, client));
            match set.warm().await {
                Ok(()) => {
                    let count = set.tools().await.map(|tools| tools.len()).unwrap_or(0);
                    tracing::info!(server = %set.specs().len(), count, "connected MCP server");
                    executors.push(set);
                }
                Err(err) => tracing::warn!(error = %err, "could not load MCP tools"),
            }
        }
    }
    if executors.len() == 1 {
        executors.remove(0)
    } else {
        Arc::new(CompositeTools::new(executors))
    }
}

async fn load_persisted_mcp_servers(
    store: &Store,
    tenant_id: TenantId,
    space_id: SpaceId,
    user_id: Option<UserId>,
    agent_id: Option<AgentId>,
    mcp_accounts: &HashMap<McpServerId, uuid::Uuid>,
) -> Result<
    Vec<(
        String,
        Arc<dyn lanting_mcp::McpClient>,
        Vec<String>,
        ApprovalPolicy,
    )>,
    lanting_store::StoreError,
> {
    let mut tx = store.begin_tenant(tenant_id).await?;
    let mut rows =
        lanting_store::space_config::worker_effective_mcp_servers(&mut tx, space_id).await?;
    let allowed = match agent_id {
        Some(agent_id) => match agents::get(&mut tx, agent_id).await {
            Ok(agent) if agent.space_id == space_id && !agent.mcp_server_ids.is_empty() => Some(
                agent
                    .mcp_server_ids
                    .into_iter()
                    .map(McpServerId::new)
                    .collect::<std::collections::HashSet<_>>(),
            ),
            Ok(_) => None,
            Err(_) => Some(std::collections::HashSet::new()),
        },
        None => None,
    };
    if let Some(allowed) = allowed {
        rows.retain(|server| allowed.contains(&server.row.id));
    }
    tx.commit().await?;
    let cipher = Cipher::from_env().ok();
    let mut clients = Vec::new();
    for server in rows {
        let oauth = StoredOAuth::from_value(&server.oauth);
        let bearer = if oauth.enabled {
            let Some(user_id) = user_id else {
                tracing::debug!(
                    server = %server.row.name,
                    "skipping OAuth MCP server because the run has no user"
                );
                continue;
            };
            let Some(token) = load_mcp_oauth_token(McpOAuthTokenRequest {
                store,
                tenant_id,
                server_id: server.row.id,
                user_id,
                server_name: &server.row.name,
                oauth_value: &server.oauth,
                cipher: cipher.as_ref(),
                connection_id: mcp_accounts.get(&server.row.id).copied(),
            })
            .await
            else {
                tracing::debug!(
                    server = %server.row.name,
                    user_id = %user_id,
                    "skipping OAuth MCP server because this user has not connected it"
                );
                continue;
            };
            Some(token)
        } else {
            match (
                cipher.as_ref(),
                server.bearer_ciphertext.as_deref(),
                server.bearer_nonce.as_deref(),
            ) {
                (Some(cipher), Some(ciphertext), Some(nonce)) => {
                    match cipher.decrypt(ciphertext, nonce) {
                        Ok(value) => Some(String::from_utf8_lossy(&value).into_owned()),
                        Err(err) => {
                            tracing::warn!(server = %server.row.name, error = %err, "could not decrypt MCP bearer token");
                            continue;
                        }
                    }
                }
                (None, Some(_), Some(_)) => {
                    tracing::warn!(server = %server.row.name, "LANTING_MASTER_KEY is missing; skipping MCP server");
                    continue;
                }
                _ => None,
            }
        };
        let client: Arc<dyn lanting_mcp::McpClient> = if server.row.transport == "http" {
            let Some(endpoint) = server.row.endpoint else {
                continue;
            };
            Arc::new(HttpMcpClient::new(endpoint, bearer))
        } else {
            let Some(command) = server.row.command else {
                continue;
            };
            let args: Vec<String> = server
                .row
                .args
                .as_array()
                .map(|items| {
                    items
                        .iter()
                        .filter_map(serde_json::Value::as_str)
                        .map(str::to_owned)
                        .collect()
                })
                .unwrap_or_default();
            match StdioMcpClient::spawn(&command, &args) {
                Ok(client) => Arc::new(client),
                Err(err) => {
                    tracing::warn!(server = %server.row.name, error = %err, "could not start stdio MCP server");
                    continue;
                }
            }
        };
        let approval = match server.row.approval_policy.as_str() {
            "auto" => ApprovalPolicy::Auto,
            "deny" => ApprovalPolicy::Deny,
            _ => ApprovalPolicy::Ask,
        };
        clients.push((server.row.name, client, server.row.allowed_tools, approval));
    }
    Ok(clients)
}

struct McpOAuthTokenRequest<'a> {
    store: &'a Store,
    tenant_id: TenantId,
    server_id: lanting_store::McpServerId,
    user_id: UserId,
    server_name: &'a str,
    oauth_value: &'a serde_json::Value,
    cipher: Option<&'a Cipher>,
    connection_id: Option<uuid::Uuid>,
}

async fn load_mcp_oauth_token(request: McpOAuthTokenRequest<'_>) -> Option<String> {
    let McpOAuthTokenRequest {
        store,
        tenant_id,
        server_id,
        user_id,
        server_name,
        oauth_value,
        cipher,
        connection_id,
    } = request;
    let mut tx = match store.begin_tenant(tenant_id).await {
        Ok(tx) => tx,
        Err(err) => {
            tracing::warn!(server = %server_name, error = %err, "could not load MCP OAuth token");
            return None;
        }
    };
    let account = match connection_id {
        Some(connection_id) => {
            integrations::get_mcp_user_oauth_account(&mut tx, server_id, user_id, connection_id)
                .await
        }
        None => integrations::get_default_mcp_user_oauth_account(&mut tx, server_id, user_id).await,
    };
    let account = match account {
        Ok(Some(account)) => account,
        Ok(None) => return None,
        Err(err) => {
            tracing::warn!(server = %server_name, error = %err, "could not load MCP OAuth token");
            return None;
        }
    };
    if let Err(err) = tx.commit().await {
        tracing::warn!(server = %server_name, error = %err, "could not load MCP OAuth token");
        return None;
    }

    let mut stored = StoredOAuth::from_value(oauth_value);
    stored.clear_tokens();
    stored.copy_tokens_from(&StoredOAuth::from_value(&account.oauth));
    let (token, refreshed) = resolve_worker_oauth_token(&mut stored, cipher, server_name).await?;
    if refreshed
        && let Err(err) = persist_mcp_oauth(
            store,
            tenant_id,
            server_id,
            user_id,
            account.id,
            &stored.tokens_only(),
        )
        .await
    {
        tracing::warn!(server = %server_name, error = %err, "could not persist refreshed MCP OAuth token");
    }
    Some(token)
}

async fn load_agent_action_oauth_token(
    store: &Store,
    tenant_id: TenantId,
    agent_id: AgentId,
    user_id: UserId,
    action: &StoredAgentAction,
    user_oauth: &serde_json::Value,
    cipher: Option<&Cipher>,
) -> Option<String> {
    let token_endpoint_auth_method = action
        .oauth_token_exchange_method
        .as_deref()
        .map(|method| {
            if method == "basic" {
                "client_secret_basic"
            } else {
                "client_secret_post"
            }
        })
        .map(str::to_owned);
    let mut stored = StoredOAuth {
        authorization_endpoint: action.oauth_authorization_url.clone(),
        token_endpoint: action.oauth_token_url.clone(),
        client_id: action.oauth_client_id.clone(),
        client_secret_ciphertext: action.oauth_client_secret_ciphertext.clone(),
        client_secret_nonce: action.oauth_client_secret_nonce.clone(),
        scopes: action.oauth_scopes.clone(),
        token_endpoint_auth_method,
        ..StoredOAuth::default()
    };
    stored.copy_tokens_from(&StoredOAuth::from_value(user_oauth));
    let label = format!("action:{}", action.name);
    let (token, refreshed) = resolve_worker_oauth_token(&mut stored, cipher, &label).await?;
    if refreshed
        && let Err(err) = persist_agent_action_oauth(
            store,
            tenant_id,
            agent_id,
            &action.name,
            user_id,
            &stored.tokens_only(),
        )
        .await
    {
        tracing::warn!(
            agent_id = %agent_id,
            action = %action.name,
            error = %err,
            "could not persist refreshed Agent Action OAuth token"
        );
    }
    Some(token)
}

async fn resolve_worker_oauth_token(
    stored: &mut StoredOAuth,
    cipher: Option<&Cipher>,
    label: &str,
) -> Option<(String, bool)> {
    if !stored.connected() {
        return None;
    }
    let Some(cipher) = cipher else {
        tracing::warn!(name = %label, "LANTING_MASTER_KEY is missing; skipping OAuth token");
        return None;
    };
    let access = decrypt_worker_oauth_field(
        cipher,
        stored.access_token_ciphertext.as_deref()?,
        stored.access_token_nonce.as_deref()?,
    )
    .ok()?;
    let now = unix_timestamp();
    let expiring = stored
        .expires_at
        .is_some_and(|expires_at| expires_at <= now + 60);
    if !expiring {
        return Some((access, false));
    }
    let metadata = worker_oauth_metadata(stored)?;
    let client_id = stored.client_id.as_deref()?;
    let client_secret = match (
        stored.client_secret_ciphertext.as_deref(),
        stored.client_secret_nonce.as_deref(),
    ) {
        (Some(ciphertext), Some(nonce)) => {
            decrypt_worker_oauth_field(cipher, ciphertext, nonce).ok()
        }
        _ => None,
    };
    let refresh_token = match (
        stored.refresh_token_ciphertext.as_deref(),
        stored.refresh_token_nonce.as_deref(),
    ) {
        (Some(ciphertext), Some(nonce)) => {
            decrypt_worker_oauth_field(cipher, ciphertext, nonce).ok()?
        }
        _ => {
            return (stored.expires_at.is_none_or(|expires_at| expires_at > now))
                .then_some((access, false));
        }
    };
    match oauth::refresh_access_token(
        &metadata,
        client_id,
        client_secret.as_deref(),
        stored.token_endpoint_auth_method.as_deref(),
        &refresh_token,
    )
    .await
    {
        Ok(token) => {
            let refreshed = token.access_token.clone();
            if let Err(err) = apply_worker_oauth_token(cipher, stored, token) {
                tracing::warn!(name = %label, error = %err, "could not seal refreshed OAuth token");
                return (stored.expires_at.is_none_or(|expires_at| expires_at > now))
                    .then_some((access, false));
            }
            Some((refreshed, true))
        }
        Err(err) => {
            tracing::warn!(name = %label, error = %err, "could not refresh OAuth token");
            (stored.expires_at.is_none_or(|expires_at| expires_at > now)).then_some((access, false))
        }
    }
}

fn worker_oauth_metadata(stored: &StoredOAuth) -> Option<AuthorizationServerMetadata> {
    Some(AuthorizationServerMetadata {
        issuer: None,
        authorization_endpoint: stored.authorization_endpoint.clone()?,
        token_endpoint: stored.token_endpoint.clone()?,
        registration_endpoint: stored.registration_endpoint.clone(),
        scopes_supported: stored.scopes.clone(),
        code_challenge_methods_supported: vec!["S256".to_owned()],
    })
}

fn decrypt_worker_oauth_field(
    cipher: &Cipher,
    ciphertext: &str,
    nonce: &str,
) -> Result<String, String> {
    let ciphertext = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(ciphertext)
        .map_err(|err| err.to_string())?;
    let nonce = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(nonce)
        .map_err(|err| err.to_string())?;
    let plaintext = cipher
        .decrypt(&ciphertext, &nonce)
        .map_err(|err| err.to_string())?;
    String::from_utf8(plaintext).map_err(|err| err.to_string())
}

fn encrypt_worker_oauth_field(cipher: &Cipher, value: &[u8]) -> Result<(String, String), String> {
    let (ciphertext, nonce) = cipher.encrypt(value).map_err(|err| err.to_string())?;
    Ok((
        base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(ciphertext),
        base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(nonce),
    ))
}

fn apply_worker_oauth_token(
    cipher: &Cipher,
    stored: &mut StoredOAuth,
    token: TokenResponse,
) -> Result<(), String> {
    let (ciphertext, nonce) = encrypt_worker_oauth_field(cipher, token.access_token.as_bytes())?;
    stored.access_token_ciphertext = Some(ciphertext);
    stored.access_token_nonce = Some(nonce);
    if let Some(refresh_token) = token.refresh_token {
        let (ciphertext, nonce) = encrypt_worker_oauth_field(cipher, refresh_token.as_bytes())?;
        stored.refresh_token_ciphertext = Some(ciphertext);
        stored.refresh_token_nonce = Some(nonce);
    }
    stored.token_type = token.token_type.or_else(|| Some("Bearer".to_owned()));
    if let Some(scope) = token.scope {
        stored.scope = Some(scope);
    }
    stored.expires_at = token
        .expires_in
        .map(|seconds| unix_timestamp() + seconds.max(0));
    Ok(())
}

async fn persist_mcp_oauth(
    store: &Store,
    tenant_id: TenantId,
    server_id: lanting_store::McpServerId,
    user_id: UserId,
    connection_id: uuid::Uuid,
    stored: &StoredOAuth,
) -> Result<(), lanting_store::StoreError> {
    let mut tx = store.begin_tenant(tenant_id).await?;
    integrations::set_mcp_user_oauth_account_tokens(
        &mut tx,
        server_id,
        user_id,
        connection_id,
        &stored.to_value(),
    )
    .await?;
    tx.commit().await?;
    Ok(())
}

async fn persist_agent_action_oauth(
    store: &Store,
    tenant_id: TenantId,
    agent_id: AgentId,
    action_name: &str,
    user_id: UserId,
    stored: &StoredOAuth,
) -> Result<(), lanting_store::StoreError> {
    let mut tx = store.begin_tenant(tenant_id).await?;
    agent_actions::set_agent_action_oauth(
        &mut tx,
        agent_id,
        action_name,
        user_id,
        &stored.to_value(),
    )
    .await?;
    tx.commit().await?;
    Ok(())
}

fn unix_timestamp() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_secs() as i64)
        .unwrap_or(0)
}

async fn load_persisted_skills(
    store: &Store,
    tenant_id: TenantId,
    space_id: SpaceId,
) -> SkillRegistry {
    let mut registry = SkillRegistry::new();
    let mut tx = match store.begin_tenant(tenant_id).await {
        Ok(tx) => tx,
        Err(err) => {
            tracing::warn!(error = %err, "could not open a transaction for skills");
            return registry;
        }
    };
    let rows = match lanting_store::space_config::effective_skills(&mut tx, space_id).await {
        Ok(rows) => rows,
        Err(err) => {
            tracing::warn!(error = %err, "could not load persisted skills");
            return registry;
        }
    };
    let _ = tx.commit().await;
    for row in rows.into_iter().filter(|row| row.enabled) {
        let files = store
            .skill_bundle_files(tenant_id, row.id)
            .await
            .map_err(|err| err.to_string())
            .unwrap_or_default()
            .into_iter()
            .collect::<HashMap<_, _>>();
        let skill = Skill {
            metadata: SkillMetadata {
                name: row.name,
                description: row.description,
                version: row.version,
                path: row.source_url.unwrap_or_default(),
                scripts: row.scripts,
                assets: row.assets,
            },
            body: row.body,
            files,
        };
        if let Err(err) = registry.register_skill(skill) {
            tracing::warn!(error = %err, "could not register persisted skill");
        }
    }
    registry
}

async fn refresh_summary(
    store: &Store,
    provider_resolver: &dyn ModelProviderResolver,
    tenant_id: TenantId,
    space_id: SpaceId,
    session_id: lanting_types::SessionId,
    model: &str,
) {
    let mut tx = match store.begin_tenant(tenant_id).await {
        Ok(tx) => tx,
        Err(err) => {
            tracing::warn!(error = %err, "could not open a transaction for session summary");
            return;
        }
    };
    match sessions::get(&mut tx, session_id).await {
        Ok(session) if session.temporary => return,
        Ok(_) => {}
        Err(err) => {
            tracing::warn!(error = %err, "could not load session for summary");
            return;
        }
    }
    let existing = match integrations::get_summary(&mut tx, session_id).await {
        Ok(summary) => summary,
        Err(err) => {
            tracing::warn!(error = %err, "could not load the existing session summary");
            return;
        }
    };
    let covered = existing
        .as_ref()
        .map(|row| i64::from(row.covered_messages.max(0)))
        .unwrap_or(0);
    let total = match messages::count_by_session(&mut tx, session_id).await {
        Ok(total) => total,
        Err(err) => {
            tracing::warn!(error = %err, "could not count messages for session summary");
            return;
        }
    };
    if total < 12 || total.saturating_sub(covered) < 8 {
        return;
    }
    let pending =
        match messages::list_after_count_by_session(&mut tx, session_id, covered, 24).await {
            Ok(messages) => messages,
            Err(err) => {
                tracing::warn!(error = %err, "could not load messages for session summary");
                return;
            }
        };
    let previous = existing
        .map(|row| row.summary)
        .unwrap_or_else(|| "none".to_owned());
    drop(tx);
    let transcript = pending
        .iter()
        .map(|message| {
            let text = message
                .parts
                .iter()
                .filter_map(|part| match part {
                    lanting_types::Part::Text { text }
                    | lanting_types::Part::Attachment { text, .. } => Some(text.as_str()),
                    _ => None,
                })
                .collect::<Vec<_>>()
                .join("\n");
            format!("{:?}: {}", message.role, text)
        })
        .collect::<Vec<_>>()
        .join("\n\n");
    let provider = match provider_resolver
        .resolve(tenant_id, space_id, None, model)
        .await
    {
        Ok(provider) => provider,
        Err(err) => {
            tracing::warn!(error = %err, "summary provider resolution failed");
            return;
        }
    };
    let request = ChatRequest {
        model: lanting_provider::upstream_model_id(model).to_owned(),
        system: Some(
            "Update the rolling conversation summary. Keep durable facts, decisions and open tasks; omit chatter."
                .to_owned(),
        ),
        messages: vec![ChatMessage::new(
            Role::User,
            vec![lanting_types::Part::Text {
                text: format!("Existing summary:\n{previous}\n\nNew turns:\n{transcript}"),
            }],
        )],
        tools: Vec::new(),
        max_output_tokens: Some(1024),
        temperature: None,
        reasoning_effort: None,
    };
    let mut stream = match provider.stream_chat(request).await {
        Ok(stream) => stream,
        Err(err) => {
            tracing::warn!(error = %err, "summary model call failed");
            return;
        }
    };
    let mut summary = String::new();
    while let Some(event) = stream.next().await {
        match event {
            Ok(StreamEvent::TextDelta { text }) => summary.push_str(&text),
            Ok(_) => {}
            Err(err) => {
                tracing::warn!(error = %err, "summary stream failed");
                return;
            }
        }
    }
    if summary.trim().is_empty() {
        return;
    }
    let mut tx = match store.begin_tenant(tenant_id).await {
        Ok(tx) => tx,
        Err(err) => {
            tracing::warn!(error = %err, "could not open a transaction to store the session summary");
            return;
        }
    };
    if let Err(err) = integrations::upsert_summary(
        &mut tx,
        space_id,
        session_id,
        summary.trim(),
        i32::try_from(covered.saturating_add(pending.len() as i64)).unwrap_or(i32::MAX),
    )
    .await
    {
        tracing::warn!(error = %err, "could not store session summary");
        return;
    }
    if let Err(err) = tx.commit().await {
        tracing::warn!(error = %err, "could not commit session summary");
    }
}

/// Delivers durable workspace audit events with HMAC signatures and retries.
async fn audit_delivery_loop(store: Store, tenant_ids: Vec<TenantId>, shutdown: Arc<AtomicBool>) {
    let cipher = match Cipher::from_env() {
        Ok(cipher) => cipher,
        Err(err) => {
            tracing::warn!(error = %err, "audit webhook delivery disabled: master key unavailable");
            while !shutdown.load(Ordering::SeqCst) {
                tokio::time::sleep(AUDIT_DELIVERY_IDLE_BACKOFF).await;
            }
            return;
        }
    };
    let client = match reqwest::Client::builder()
        .timeout(AUDIT_DELIVERY_TIMEOUT)
        .redirect(reqwest::redirect::Policy::none())
        .build()
    {
        Ok(client) => client,
        Err(err) => {
            tracing::error!(error = %err, "audit webhook delivery disabled: HTTP client unavailable");
            while !shutdown.load(Ordering::SeqCst) {
                tokio::time::sleep(AUDIT_DELIVERY_IDLE_BACKOFF).await;
            }
            return;
        }
    };
    let mut next_tenant = 0usize;

    while !shutdown.load(Ordering::SeqCst) {
        match claim_audit_delivery_round_robin(&store, &tenant_ids, &mut next_tenant).await {
            Ok(Some(delivery)) => {
                deliver_audit_webhook(&client, &cipher, &store, &delivery).await;
            }
            Ok(None) => tokio::time::sleep(AUDIT_DELIVERY_IDLE_BACKOFF).await,
            Err(err) => {
                tracing::warn!(error = %err, "could not claim an audit webhook delivery");
                tokio::time::sleep(AUDIT_DELIVERY_IDLE_BACKOFF).await;
            }
        }
    }
}

async fn claim_audit_delivery_round_robin(
    store: &Store,
    tenant_ids: &[TenantId],
    next_tenant: &mut usize,
) -> Result<Option<AuditWebhookDeliveryRow>, lanting_store::StoreError> {
    if tenant_ids.is_empty() {
        return Ok(None);
    }
    let start = *next_tenant % tenant_ids.len();
    for offset in 0..tenant_ids.len() {
        let index = (start + offset) % tenant_ids.len();
        let tenant_id = tenant_ids[index];
        let mut tx = store.begin_tenant(tenant_id).await?;
        let delivery = audit_webhooks::claim_due(&mut tx, chrono::Utc::now()).await?;
        tx.commit().await?;
        if let Some(delivery) = delivery {
            *next_tenant = (index + 1) % tenant_ids.len();
            return Ok(Some(delivery));
        }
    }
    *next_tenant = start;
    Ok(None)
}

async fn deliver_audit_webhook(
    client: &reqwest::Client,
    cipher: &Cipher,
    store: &Store,
    delivery: &AuditWebhookDeliveryRow,
) {
    let secret = match cipher.decrypt(&delivery.secret_ciphertext, &delivery.secret_nonce) {
        Ok(secret) => match String::from_utf8(secret) {
            Ok(secret) => secret,
            Err(_) => {
                mark_audit_delivery_failed(
                    store,
                    delivery,
                    None,
                    "audit webhook signing secret is not valid UTF-8",
                )
                .await;
                return;
            }
        },
        Err(_) => {
            mark_audit_delivery_failed(
                store,
                delivery,
                None,
                "could not decrypt the audit webhook signing secret",
            )
            .await;
            return;
        }
    };
    let payload = audit_webhook_payload(delivery);
    let body = match serde_json::to_vec(&payload) {
        Ok(body) => body,
        Err(err) => {
            mark_audit_delivery_failed(
                store,
                delivery,
                None,
                &format!("could not encode audit webhook payload: {err}"),
            )
            .await;
            return;
        }
    };
    let timestamp = chrono::Utc::now().timestamp();
    let signature = audit_webhook_signature(&secret, timestamp, &body);
    let response = client
        .post(&delivery.endpoint)
        .header("content-type", "application/json")
        .header("user-agent", "lanting-audit-webhook/1")
        .header("x-lanting-delivery", delivery.id.to_string())
        .header("x-lanting-timestamp", timestamp.to_string())
        .header("x-lanting-signature", signature)
        .header("x-lanting-event", &delivery.action)
        .body(body)
        .send()
        .await;
    match response {
        Ok(response) if response.status().is_success() => {
            mark_audit_delivery_delivered(store, delivery, response.status().as_u16() as i32).await;
        }
        Ok(response) => {
            mark_audit_delivery_failed(
                store,
                delivery,
                Some(response.status().as_u16() as i32),
                &format!("audit webhook returned HTTP {}", response.status()),
            )
            .await;
        }
        Err(err) => {
            mark_audit_delivery_failed(
                store,
                delivery,
                None,
                &format!("audit webhook request failed: {err}"),
            )
            .await;
        }
    }
}

fn audit_webhook_payload(delivery: &AuditWebhookDeliveryRow) -> serde_json::Value {
    serde_json::json!({
        "type": "audit.event",
        "id": delivery.audit_event_id,
        "delivery_id": delivery.id,
        "tenant_id": delivery.tenant_id,
        "space_id": delivery.space_id,
        "user_id": delivery.user_id,
        "action": delivery.action,
        "resource": delivery.resource,
        "metadata": delivery.metadata,
        "created_at": delivery.event_created_at,
    })
}

fn audit_webhook_signature(secret: &str, timestamp: i64, body: &[u8]) -> String {
    let mut mac =
        Hmac::<Sha256>::new_from_slice(secret.as_bytes()).expect("HMAC accepts keys of any length");
    mac.update(timestamp.to_string().as_bytes());
    mac.update(b".");
    mac.update(body);
    format!("sha256={}", hex::encode(mac.finalize().into_bytes()))
}

async fn mark_audit_delivery_delivered(
    store: &Store,
    delivery: &AuditWebhookDeliveryRow,
    status: i32,
) {
    let result = async {
        let mut tx = store.begin_tenant(delivery.tenant_id).await?;
        audit_webhooks::mark_delivered(&mut tx, delivery, status, chrono::Utc::now()).await?;
        tx.commit().await?;
        Ok::<_, lanting_store::StoreError>(())
    }
    .await;
    if let Err(err) = result {
        tracing::warn!(%err, delivery_id = %delivery.id, "could not mark audit delivery successful");
    }
}

async fn mark_audit_delivery_failed(
    store: &Store,
    delivery: &AuditWebhookDeliveryRow,
    status: Option<i32>,
    error: &str,
) {
    let result = async {
        let mut tx = store.begin_tenant(delivery.tenant_id).await?;
        audit_webhooks::mark_failed(&mut tx, delivery, status, error, chrono::Utc::now()).await?;
        tx.commit().await?;
        Ok::<_, lanting_store::StoreError>(())
    }
    .await;
    if let Err(err) = result {
        tracing::warn!(%err, delivery_id = %delivery.id, "could not record audit delivery failure");
    }
}

/// Rebuilds memory vectors invalidated by a workspace embedding-model change.
async fn reembed_memory_loop(
    store: Store,
    tenant_ids: Vec<TenantId>,
    resolver: Arc<ModelResolver>,
    shutdown: Arc<AtomicBool>,
) {
    while !shutdown.load(Ordering::SeqCst) {
        for tenant_id in &tenant_ids {
            if let Err(err) = reembed_memory_batch(&store, *tenant_id, &resolver).await {
                tracing::warn!(
                    tenant_id = %tenant_id,
                    error = %err,
                    "memory embedding rebuild failed"
                );
            }
        }
        tokio::time::sleep(MEMORY_REEMBED_BACKOFF).await;
    }
}

async fn reembed_memory_batch(
    store: &Store,
    tenant_id: TenantId,
    resolver: &ModelResolver,
) -> Result<(), String> {
    let mut tx = store
        .begin_tenant(tenant_id)
        .await
        .map_err(|err| err.to_string())?;
    let rows = memories::list_missing_embeddings(&mut tx, 32)
        .await
        .map_err(|err| err.to_string())?;
    tx.commit().await.map_err(|err| err.to_string())?;

    for memory in rows {
        let resolved = match resolver
            .resolve_role(
                tenant_id,
                memory.space_id,
                memory.user_id,
                ModelRole::Embedding,
            )
            .await
        {
            Ok(model) => model,
            Err(err)
                if matches!(
                    err.code(),
                    "model_configuration_required" | "model_configuration_unavailable"
                ) =>
            {
                return Ok(());
            }
            Err(err) => return Err(err.to_string()),
        };
        let mut vectors = resolved
            .provider
            .embed(EmbedRequest {
                model: resolved.reference.model().to_owned(),
                input: vec![memory.content.clone()],
            })
            .await
            .map_err(|err| err.to_string())?;
        let Some(vector) = vectors
            .drain(..)
            .next()
            .filter(|vector| vector.len() == lanting_knowledge::SCHEMA_EMBEDDING_DIM)
        else {
            return Err("embedding provider returned an invalid memory vector".to_owned());
        };
        let mut tx = store
            .begin_tenant(tenant_id)
            .await
            .map_err(|err| err.to_string())?;
        memories::set_embedding(&mut tx, memory.id, &vector)
            .await
            .map_err(|err| err.to_string())?;
        tx.commit().await.map_err(|err| err.to_string())?;
    }
    Ok(())
}

/// Polls `documents.status = 'pending'` and ingests them until `shutdown` is
/// set.
///
/// Each iteration claims at most one document (flipping it to `indexing`
/// inside the claim), then hands it to
/// [`lanting_knowledge::ingest_document`], which chunks, embeds, stores the
/// chunks and marks the document `ready` — or `failed` with `documents.error`
/// set when any step fails. An empty queue, a claim failure and a finished
/// document are all followed by the same 500 ms backoff, so an idle worker is
/// cheap and a broken upstream cannot spin the loop.
async fn ingest_loop(
    store: Store,
    tenant_ids: Vec<TenantId>,
    resolver: Arc<ModelResolver>,
    object_store: Option<S3Store>,
    shutdown: Arc<AtomicBool>,
) {
    let options = IngestOptions::default();
    let mut next_tenant = 0usize;

    while !shutdown.load(Ordering::SeqCst) {
        match claim_pending_round_robin(&store, &tenant_ids, &mut next_tenant).await {
            Ok(Some((tenant_id, document))) => {
                let resolved_model = match resolver
                    .resolve_role(
                        tenant_id,
                        document.document.space_id,
                        None,
                        ModelRole::Embedding,
                    )
                    .await
                {
                    Ok(model) => model,
                    Err(err) => {
                        let message = format!("{}: {err}", err.code());
                        tracing::warn!(
                            document_id = %document.document.id,
                            error = %message,
                            "embedding model is not configured"
                        );
                        let _ =
                            mark_failed(&store, tenant_id, document.document.id, &message).await;
                        continue;
                    }
                };
                let mut document_options = options.clone();
                document_options.embedding_model = resolved_model.reference.model().to_owned();
                document_options.embedding_dim = lanting_knowledge::SCHEMA_EMBEDDING_DIM;
                ingest_one(
                    &store,
                    tenant_id,
                    &document,
                    resolved_model.provider.as_ref(),
                    &document_options,
                    object_store.as_ref(),
                )
                .await;
            }
            Ok(None) => tokio::time::sleep(IDLE_BACKOFF).await,
            Err(err) => {
                tracing::warn!(error = %err, "could not claim a pending document");
                tokio::time::sleep(IDLE_BACKOFF).await;
            }
        }
    }
}

async fn claim_pending_round_robin(
    store: &Store,
    tenant_ids: &[TenantId],
    next_tenant: &mut usize,
) -> Result<Option<(TenantId, DocumentWithContent)>, lanting_store::StoreError> {
    if tenant_ids.is_empty() {
        return Ok(None);
    }
    let start = *next_tenant % tenant_ids.len();
    for offset in 0..tenant_ids.len() {
        let index = (start + offset) % tenant_ids.len();
        let tenant_id = tenant_ids[index];
        if let Some(document) = claim_pending(store, tenant_id).await? {
            *next_tenant = (index + 1) % tenant_ids.len();
            return Ok(Some((tenant_id, document)));
        }
    }
    *next_tenant = start;
    Ok(None)
}

/// Claims the oldest `pending` document of `tenant_id`, if any.
async fn claim_pending(
    store: &Store,
    tenant_id: TenantId,
) -> Result<Option<DocumentWithContent>, lanting_store::StoreError> {
    let mut tx = store.begin_tenant(tenant_id).await?;
    let document = documents::claim_next_pending(&mut tx).await?;
    tx.commit().await?;

    Ok(document)
}

/// Ingests one claimed document and logs its outcome.
async fn ingest_one(
    store: &Store,
    tenant_id: TenantId,
    document: &DocumentWithContent,
    provider: &dyn ModelProvider,
    options: &IngestOptions,
    object_store: Option<&S3Store>,
) {
    let document_id = document.document.id;
    tracing::info!(
        document_id = %document_id,
        name = %document.document.name,
        bytes = document.content.len(),
        "ingesting document"
    );

    // A failure here has already been recorded in `documents.error` by
    // `ingest_document`; the loop only logs it and moves on.
    let resolved = match resolve_document(document, object_store).await {
        Ok(document) => document,
        Err(err) => {
            tracing::error!(document_id = %document_id, error = %err, "document extraction failed");
            let _ = mark_failed(store, tenant_id, document_id, &err).await;
            return;
        }
    };

    match ingest_document(store, tenant_id, &resolved, provider, options).await {
        Ok(outcome) => tracing::info!(
            document_id = %document_id,
            chunks = outcome.chunks,
            "document ready"
        ),
        Err(err) => tracing::error!(
            document_id = %document_id,
            error = %err,
            "document ingestion failed"
        ),
    }
}

async fn resolve_document(
    document: &DocumentWithContent,
    object_store: Option<&S3Store>,
) -> Result<DocumentWithContent, String> {
    if !document.content.trim().is_empty() {
        return Ok(document.clone());
    }
    let key = document
        .document
        .object_key
        .as_deref()
        .ok_or_else(|| "document has neither inline content nor object_key".to_owned())?;
    let store = object_store.ok_or_else(|| "object storage is not configured".to_owned())?;
    let bytes = store.get(key).await.map_err(|err| err.to_string())?;
    let content = extract_text(&document.document.mime, &bytes).map_err(|err| err.to_string())?;
    Ok(DocumentWithContent {
        document: document.document.clone(),
        content,
    })
}

async fn mark_failed(
    store: &Store,
    tenant_id: TenantId,
    document_id: lanting_store::DocumentId,
    error: &str,
) -> Result<(), lanting_store::StoreError> {
    let message: String = error.chars().take(500).collect();
    let mut tx = store.begin_tenant(tenant_id).await?;
    documents::set_status(
        &mut tx,
        document_id,
        lanting_store::DocumentStatus::Failed,
        Some(&message),
    )
    .await?;
    tx.commit().await
}

fn local_computer_enabled() -> bool {
    matches!(
        std::env::var(ENV_LOCAL_COMPUTER_ENABLED)
            .unwrap_or_default()
            .trim()
            .to_ascii_lowercase()
            .as_str(),
        "1" | "true" | "yes" | "on"
    )
}

fn local_computer_id() -> ComputerId {
    ComputerId::new(
        LOCAL_COMPUTER_ID
            .parse()
            .expect("the built-in local computer id is a valid UUID"),
    )
}

async fn find_attached_computer(
    store: &Store,
    tenant_id: TenantId,
    space_id: SpaceId,
) -> Option<ComputerId> {
    match find_ready_computer(store, tenant_id, space_id).await {
        Some(computer_id) => Some(computer_id),
        None if local_computer_enabled() => Some(local_computer_id()),
        None => None,
    }
}

async fn find_ready_computer(
    store: &Store,
    tenant_id: TenantId,
    space_id: SpaceId,
) -> Option<ComputerId> {
    let mut tx = match store.begin_tenant(tenant_id).await {
        Ok(tx) => tx,
        Err(err) => {
            tracing::warn!(error = %err, "could not inspect computers for the worker");
            return None;
        }
    };
    let rows = match computers::list(&mut tx, Some(space_id), computers::MAX_LIST_LIMIT).await {
        Ok(rows) => rows,
        Err(err) => {
            tracing::warn!(error = %err, "could not list computers for the worker");
            return None;
        }
    };
    let _ = tx.commit().await;
    rows.into_iter()
        .find(|row| matches!(row.state, ComputerState::Ready | ComputerState::Idle))
        .map(|row| row.id)
}

/// Claims the oldest queued run whose own space is still under the daily quota.
async fn claim_next(
    store: &Store,
    tenant_id: TenantId,
    from: chrono::DateTime<chrono::Utc>,
    to: chrono::DateTime<chrono::Utc>,
    max_runs_per_day: i64,
) -> Result<Option<RunRow>, lanting_store::StoreError> {
    let mut tx = store.begin_tenant(tenant_id).await?;
    let run = runs::claim_next_with_quota(&mut tx, from, to, max_runs_per_day).await?;
    tx.commit().await?;

    Ok(run)
}

/// Claims from the configured tenants in round-robin order.
///
/// The cursor advances after every successful claim so a busy tenant cannot
/// starve the queues of the other tenants.
async fn claim_next_round_robin(
    store: &Store,
    tenant_ids: &[TenantId],
    next_tenant: &mut usize,
    from: chrono::DateTime<chrono::Utc>,
    to: chrono::DateTime<chrono::Utc>,
    max_runs_per_day: i64,
) -> Result<Option<(TenantId, RunRow)>, lanting_store::StoreError> {
    if tenant_ids.is_empty() {
        return Ok(None);
    }
    let start = *next_tenant % tenant_ids.len();
    for offset in 0..tenant_ids.len() {
        let index = (start + offset) % tenant_ids.len();
        let tenant_id = tenant_ids[index];
        if let Some(run) = claim_next(store, tenant_id, from, to, max_runs_per_day).await? {
            *next_tenant = (index + 1) % tenant_ids.len();
            return Ok(Some((tenant_id, run)));
        }
    }
    *next_tenant = start;
    Ok(None)
}

/// Executes one claimed run and logs its outcome.
async fn execute(
    executor: &RunExecutor,
    store: &Store,
    run: &RunRow,
    tenant_id: TenantId,
) -> Option<lanting_types::RunStatus> {
    tracing::info!(run_id = %run.id, model = %run.model, "executing run");

    match executor.process(store, run.id, tenant_id).await {
        Ok(outcome) => {
            tracing::info!(
                run_id = %run.id,
                status = ?outcome.status,
                events = outcome.events,
                "run finished"
            );
            Some(outcome.status)
        }
        Err(err) => {
            tracing::error!(run_id = %run.id, error = %err, "run execution failed");
            None
        }
    }
}

/// Advances a durable goal after its current run has reached a terminal state.
///
/// The run loop calls this before summary generation so a queued continuation
/// can be claimed by another worker immediately.
async fn finish_goal_run(
    store: &Store,
    tenant_id: TenantId,
    run_id: RunId,
    status: lanting_types::RunStatus,
) -> Result<(), lanting_store::StoreError> {
    let mut tx = store.begin_tenant(tenant_id).await?;
    goals::finish_run(&mut tx, run_id, status).await?;
    tx.commit().await?;
    Ok(())
}

/// Installs the tracing subscriber with the configured filter directive.
fn init_tracing(log_level: &str) {
    let filter = EnvFilter::try_new(log_level).unwrap_or_else(|_| EnvFilter::new("info"));
    let _ = tracing_subscriber::fmt().with_env_filter(filter).try_init();
}

/// Opens the Redis client and checks that it is reachable.
///
/// Without Redis the worker still executes runs — it only loses the fan-out of
/// run events to the gateways, which then tail the event log by polling — so an
/// unreachable Redis is a warning, not a startup failure.
async fn open_redis(redis_url: &str) -> Option<redis::Client> {
    let client = match redis::Client::open(redis_url) {
        Ok(client) => client,
        Err(err) => {
            tracing::warn!(error = %err, "LANTING_REDIS_URL is not a usable Redis URL; run events will not be published");
            return None;
        }
    };

    match client.get_multiplexed_async_connection().await {
        Ok(_) => Some(client),
        Err(err) => {
            tracing::warn!(error = %err, "could not reach Redis; run events will not be published");
            None
        }
    }
}

struct WorkerProviderResolver {
    resolver: Arc<ModelResolver>,
}

impl WorkerProviderResolver {
    fn new(resolver: Arc<ModelResolver>) -> Self {
        Self { resolver }
    }
}

#[async_trait::async_trait]
impl ModelProviderResolver for WorkerProviderResolver {
    async fn resolve(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        actor_user_id: Option<UserId>,
        model: &str,
    ) -> Result<Arc<dyn ModelProvider>, String> {
        self.resolver
            .resolve_reference(tenant_id, space_id, actor_user_id, model, ModelRole::Chat)
            .await
            .map(|resolved| resolved.provider)
            .map_err(|err| format!("{}: {err}", err.code()))
    }

    async fn resolve_embedding(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        actor_user_id: Option<UserId>,
    ) -> Result<(Arc<dyn ModelProvider>, String), String> {
        let resolved = self
            .resolver
            .resolve_role(tenant_id, space_id, actor_user_id, ModelRole::Embedding)
            .await
            .map_err(|err| format!("{}: {err}", err.code()))?;
        Ok((resolved.provider, resolved.reference.model().to_owned()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tenant_id(value: u128) -> TenantId {
        format!("00000000-0000-0000-0000-{value:012x}")
            .parse()
            .expect("valid test tenant id")
    }

    #[test]
    fn audit_webhook_signatures_bind_timestamp_and_body() {
        let body = br#"{"type":"audit.event"}"#;
        let first = audit_webhook_signature("lanting_whsec_test", 1_700_000_000, body);
        let second = audit_webhook_signature("lanting_whsec_test", 1_700_000_001, body);
        assert!(first.starts_with("sha256="));
        assert_ne!(first, second);
        assert_ne!(
            first,
            audit_webhook_signature("lanting_whsec_test", 1_700_000_000, br#"{"type":"x"}"#)
        );
    }

    #[tokio::test]
    async fn audit_webhook_worker_signs_and_marks_delivery() {
        let Some(url) = std::env::var("LANTING_TEST_DATABASE_URL")
            .ok()
            .filter(|value| !value.trim().is_empty())
        else {
            println!("skipping: set LANTING_TEST_DATABASE_URL to run audit webhook delivery test");
            return;
        };
        let store = Store::connect(&url).await.expect("connect test database");
        let tenant = TenantId::new(uuid::Uuid::new_v4());
        let suffix = uuid::Uuid::new_v4();
        let mut tx = store.begin_tenant(tenant).await.expect("begin tenant");
        lanting_store::tenants::create(&mut tx, &format!("audit-{tenant}"), "Audit Worker")
            .await
            .expect("create tenant");
        let space = lanting_store::spaces::create(&mut tx, "General")
            .await
            .expect("create space");
        let user = lanting_store::users::upsert_by_email(
            &mut tx,
            &format!("audit-worker-{suffix}@example.invalid"),
            "Audit Worker",
        )
        .await
        .expect("create user");
        tx.commit().await.expect("commit fixture");

        let captured = Arc::new(std::sync::Mutex::new(
            None::<(String, String, String, Vec<u8>)>,
        ));
        let sink = captured.clone();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind audit sink");
        let address = listener.local_addr().expect("audit sink address");
        let app = axum::Router::new()
            .route(
                "/audit",
                axum::routing::post(
                    move |headers: axum::http::HeaderMap, body: axum::body::Bytes| {
                        let sink = sink.clone();
                        async move {
                            *sink.lock().unwrap() = Some((
                                headers["x-lanting-delivery"].to_str().unwrap().to_owned(),
                                headers["x-lanting-timestamp"].to_str().unwrap().to_owned(),
                                headers["x-lanting-signature"].to_str().unwrap().to_owned(),
                                body.to_vec(),
                            ));
                            axum::http::StatusCode::ACCEPTED
                        }
                    },
                ),
            )
            .route(
                "/fail",
                axum::routing::post(|| async { axum::http::StatusCode::INTERNAL_SERVER_ERROR }),
            );
        tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        let cipher = Cipher::from_bytes(&[0x33; 32]).expect("test cipher");
        let secret = "lanting_whsec_worker_test";
        let (ciphertext, nonce) = cipher.encrypt(secret.as_bytes()).unwrap();
        let mut tx = store.begin_tenant(tenant).await.expect("begin webhook");
        audit_webhooks::upsert(
            &mut tx,
            audit_webhooks::NewAuditWebhook {
                space_id: space.id,
                enabled: true,
                endpoint: &format!("http://{address}/audit"),
                secret_ciphertext: &ciphertext,
                secret_nonce: &nonce,
                created_by_user_id: user.id,
            },
        )
        .await
        .expect("create webhook");
        lanting_store::audit::record(
            &mut tx,
            space.id,
            user.id,
            "audit_worker.test",
            "resource-1",
            Some(serde_json::json!({"source": "worker-test"})),
        )
        .await
        .expect("record audit event");
        let delivery = audit_webhooks::claim_due(&mut tx, chrono::Utc::now())
            .await
            .expect("claim delivery")
            .expect("delivery row");
        tx.commit().await.expect("commit webhook");

        let client = reqwest::Client::builder()
            .timeout(AUDIT_DELIVERY_TIMEOUT)
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .expect("build client");
        deliver_audit_webhook(&client, &cipher, &store, &delivery).await;

        let captured = captured
            .lock()
            .unwrap()
            .clone()
            .expect("sink received request");
        assert_eq!(captured.0, delivery.id.to_string());
        let timestamp = captured.1.parse::<i64>().unwrap();
        assert_eq!(
            captured.2,
            audit_webhook_signature(secret, timestamp, &captured.3)
        );
        let payload: serde_json::Value = serde_json::from_slice(&captured.3).unwrap();
        assert_eq!(payload["action"], serde_json::json!("audit_worker.test"));
        assert_eq!(payload["resource"], serde_json::json!("resource-1"));

        let mut tx = store.begin_tenant(tenant).await.expect("read delivery");
        let stored = audit_webhooks::get_delivery(&mut tx, delivery.id)
            .await
            .expect("load delivery")
            .expect("stored delivery");
        tx.commit().await.expect("commit delivery read");
        assert!(stored.delivered_at.is_some());
        assert_eq!(stored.last_http_status, Some(202));

        let mut tx = store
            .begin_tenant(tenant)
            .await
            .expect("begin failing webhook");
        audit_webhooks::upsert(
            &mut tx,
            audit_webhooks::NewAuditWebhook {
                space_id: space.id,
                enabled: true,
                endpoint: &format!("http://{address}/fail"),
                secret_ciphertext: &ciphertext,
                secret_nonce: &nonce,
                created_by_user_id: user.id,
            },
        )
        .await
        .expect("switch to failing endpoint");
        lanting_store::audit::record(
            &mut tx,
            space.id,
            user.id,
            "audit_worker.failure",
            "resource-2",
            None,
        )
        .await
        .expect("record failing event");
        let failed_delivery = audit_webhooks::claim_due(&mut tx, chrono::Utc::now())
            .await
            .expect("claim failing delivery")
            .expect("failing delivery row");
        tx.commit().await.expect("commit failing delivery");
        deliver_audit_webhook(&client, &cipher, &store, &failed_delivery).await;

        let mut tx = store.begin_tenant(tenant).await.expect("read failure");
        let stored = audit_webhooks::get_delivery(&mut tx, failed_delivery.id)
            .await
            .expect("load failing delivery")
            .expect("stored failing delivery");
        let webhook = audit_webhooks::get(&mut tx, space.id)
            .await
            .expect("load webhook health")
            .expect("webhook row");
        tx.commit().await.expect("commit failure read");
        assert!(stored.delivered_at.is_none());
        assert!(stored.failed_at.is_none());
        assert_eq!(stored.attempts, 1);
        assert_eq!(stored.last_http_status, Some(500));
        assert_eq!(webhook.consecutive_failures, 1);
        assert!(
            webhook
                .last_error
                .as_deref()
                .is_some_and(|error| error.contains("HTTP 500"))
        );
    }

    #[test]
    fn worker_tenant_list_defaults_and_deduplicates() {
        let default = tenant_id(1);
        assert_eq!(worker_tenant_ids(default, None).unwrap(), vec![default]);

        let first = tenant_id(2);
        let second = tenant_id(3);
        let raw = format!("{first}, {second}, {first}");
        assert_eq!(
            worker_tenant_ids(default, Some(&raw)).unwrap(),
            vec![first, second]
        );
    }

    #[test]
    fn worker_tenant_list_rejects_invalid_entries() {
        let default = tenant_id(1);
        assert!(worker_tenant_ids(default, Some("not-a-uuid")).is_err());
        assert!(worker_tenant_ids(default, Some("")).is_ok());
        assert!(worker_tenant_ids(default, Some(&format!("{default},"))).is_err());
    }

    #[test]
    fn model_resolution_requires_an_exact_database_reference() {
        assert!(lanting_provider::parse_model_reference("gpt-4o").is_none());
        assert!(lanting_provider::parse_model_reference("openai:gpt-4o").is_none());
        assert!(
            lanting_provider::parse_model_reference(
                "credential:00000000-0000-0000-0000-000000000001:gpt-4o"
            )
            .is_some()
        );
    }

    #[test]
    fn agent_action_secrets_are_decrypted_from_the_agent_payload() {
        let cipher = Cipher::from_bytes(&[0x22; 32]).unwrap();
        let (ciphertext, nonce) = cipher.encrypt(b"placeholder-secret").unwrap();
        let action = StoredAgentAction {
            name: "lookup".to_owned(),
            description: String::new(),
            method: "GET".to_owned(),
            url: "https://api.example.invalid/users".to_owned(),
            parameters: Vec::new(),
            request_body: None,
            request_body_required: false,
            auth_type: lanting_store::agent_actions::AgentActionAuthType::Bearer,
            auth_name: None,
            auth_location: None,
            secret_ciphertext: Some(
                base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(ciphertext),
            ),
            secret_nonce: Some(base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(nonce)),
            oauth_authorization_url: None,
            oauth_token_url: None,
            oauth_client_id: None,
            oauth_client_secret_ciphertext: None,
            oauth_client_secret_nonce: None,
            oauth_scopes: Vec::new(),
            oauth_token_exchange_method: None,
        };
        assert_eq!(
            decrypt_agent_action_secret(Some(&cipher), &action).unwrap(),
            Some("placeholder-secret".to_owned())
        );
        assert!(decrypt_agent_action_secret(None, &action).is_err());
    }

    #[tokio::test]
    async fn unexpired_agent_action_oauth_token_is_used_without_refresh() {
        let cipher = Cipher::from_bytes(&[0x44; 32]).unwrap();
        let (ciphertext, nonce) = cipher.encrypt(b"oauth-access-token").unwrap();
        let mut stored = StoredOAuth {
            authorization_endpoint: Some("https://auth.example.invalid/authorize".to_owned()),
            token_endpoint: Some("https://auth.example.invalid/token".to_owned()),
            client_id: Some("client-1".to_owned()),
            access_token_ciphertext: Some(
                base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(ciphertext),
            ),
            access_token_nonce: Some(
                base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(nonce),
            ),
            expires_at: Some(unix_timestamp() + 3600),
            ..StoredOAuth::default()
        };
        let (token, refreshed) =
            resolve_worker_oauth_token(&mut stored, Some(&cipher), "action:lookup")
                .await
                .expect("resolve token");
        assert_eq!(token, "oauth-access-token");
        assert!(!refreshed);
    }

    struct ImageProvider;

    #[async_trait::async_trait]
    impl ModelProvider for ImageProvider {
        fn name(&self) -> &'static str {
            "openai"
        }

        fn capabilities(&self, _model: &str) -> lanting_provider::ModelCapabilities {
            lanting_provider::ModelCapabilities::conservative()
        }

        async fn stream_chat(
            &self,
            _req: ChatRequest,
        ) -> Result<lanting_provider::EventStream, lanting_provider::ProviderError> {
            Err(lanting_provider::ProviderError::Unsupported(
                "not used".to_owned(),
            ))
        }

        async fn embed(
            &self,
            _req: lanting_provider::EmbedRequest,
        ) -> Result<Vec<Vec<f32>>, lanting_provider::ProviderError> {
            Err(lanting_provider::ProviderError::Unsupported(
                "not used".to_owned(),
            ))
        }

        async fn generate_image(
            &self,
            _req: ImageRequest,
        ) -> Result<lanting_provider::ImageResponse, lanting_provider::ProviderError> {
            Ok(lanting_provider::ImageResponse {
                images: vec![lanting_provider::GeneratedImage {
                    url: None,
                    b64_json: Some("QUJD".to_owned()),
                }],
                revised_prompt: Some("a red fox".to_owned()),
            })
        }
    }

    struct ImageResolver;

    #[async_trait::async_trait]
    impl ModelProviderResolver for ImageResolver {
        async fn resolve(
            &self,
            _tenant_id: TenantId,
            _space_id: SpaceId,
            _actor_user_id: Option<UserId>,
            _model: &str,
        ) -> Result<Arc<dyn ModelProvider>, String> {
            Ok(Arc::new(ImageProvider))
        }
    }

    #[tokio::test]
    async fn image_generate_tool_returns_inline_image_data() {
        let tool = ImageGenerateTool::new(Arc::new(ImageResolver));
        let tenant: TenantId = tenant_id(1);
        let space: SpaceId = "00000000-0000-0000-0000-000000000002".parse().unwrap();
        let session: lanting_types::SessionId =
            "00000000-0000-0000-0000-000000000003".parse().unwrap();
        let run: lanting_types::RunId = "00000000-0000-0000-0000-000000000004".parse().unwrap();
        let output = tool
            .execute(
                &ToolContext {
                    tenant_id: tenant,
                    space_id: space,
                    session_id: session,
                    run_id: run,
                    user_id: None,
                    agent_id: None,
                    computer_id: None,
                    workspace_root: None,
                    permission_mode: "request".to_owned(),
                },
                serde_json::json!({"prompt": "a fox"}),
            )
            .await
            .unwrap();
        assert!(!output.is_error);
        assert_eq!(output.image_urls, vec!["data:image/png;base64,QUJD"]);
        assert!(output.content.contains("a red fox"));
    }

    struct VideoProvider;

    #[async_trait::async_trait]
    impl ModelProvider for VideoProvider {
        fn name(&self) -> &'static str {
            "openai"
        }

        fn capabilities(&self, _model: &str) -> lanting_provider::ModelCapabilities {
            lanting_provider::ModelCapabilities::conservative()
        }

        async fn stream_chat(
            &self,
            _req: ChatRequest,
        ) -> Result<lanting_provider::EventStream, lanting_provider::ProviderError> {
            Err(lanting_provider::ProviderError::Unsupported(
                "not used".to_owned(),
            ))
        }

        async fn embed(
            &self,
            _req: lanting_provider::EmbedRequest,
        ) -> Result<Vec<Vec<f32>>, lanting_provider::ProviderError> {
            Err(lanting_provider::ProviderError::Unsupported(
                "not used".to_owned(),
            ))
        }

        async fn generate_video(
            &self,
            req: VideoRequest,
        ) -> Result<lanting_provider::VideoResponse, lanting_provider::ProviderError> {
            assert_eq!(req.model, "sora-2");
            assert_eq!(req.seconds, Some(8));
            Ok(lanting_provider::VideoResponse {
                videos: vec![lanting_provider::GeneratedVideo {
                    bytes: vec![0, 1, 2, 3],
                    mime: "video/mp4".to_owned(),
                    provider_id: Some("video_job_1".to_owned()),
                }],
            })
        }

        async fn remix_video(
            &self,
            req: RemixVideoRequest,
        ) -> Result<lanting_provider::VideoResponse, lanting_provider::ProviderError> {
            assert_eq!(req.video_id, "video_123");
            assert_eq!(req.prompt, "make it rain");
            Ok(lanting_provider::VideoResponse {
                videos: vec![lanting_provider::GeneratedVideo {
                    bytes: vec![4, 5, 6, 7],
                    mime: "video/mp4".to_owned(),
                    provider_id: Some("video_remixed".to_owned()),
                }],
            })
        }
    }

    struct VideoResolver;

    #[async_trait::async_trait]
    impl ModelProviderResolver for VideoResolver {
        async fn resolve(
            &self,
            _tenant_id: TenantId,
            _space_id: SpaceId,
            _actor_user_id: Option<UserId>,
            _model: &str,
        ) -> Result<Arc<dyn ModelProvider>, String> {
            Ok(Arc::new(VideoProvider))
        }
    }

    struct PublishedVideo {
        mime: String,
        bytes: Vec<u8>,
        provider: String,
        provider_id: Option<String>,
        model: String,
    }

    #[derive(Default)]
    struct RecordingPublisher {
        published: std::sync::Mutex<Vec<PublishedVideo>>,
    }

    #[async_trait::async_trait]
    impl VideoPublisher for RecordingPublisher {
        async fn publish(
            &self,
            _ctx: &ToolContext,
            mime: &str,
            bytes: &[u8],
            provider: &str,
            provider_id: Option<&str>,
            model: &str,
        ) -> Result<String, ToolError> {
            self.published.lock().unwrap().push(PublishedVideo {
                mime: mime.to_owned(),
                bytes: bytes.to_vec(),
                provider: provider.to_owned(),
                provider_id: provider_id.map(str::to_owned),
                model: model.to_owned(),
            });
            Ok("/media/video-token".to_owned())
        }
    }

    #[tokio::test]
    async fn video_generate_tool_publishes_generated_clip() {
        let publisher = Arc::new(RecordingPublisher::default());
        let tool = VideoGenerateTool::with_publisher(Arc::new(VideoResolver), publisher.clone());
        let tenant: TenantId = tenant_id(1);
        let space: SpaceId = "00000000-0000-0000-0000-000000000002".parse().unwrap();
        let session: lanting_types::SessionId =
            "00000000-0000-0000-0000-000000000003".parse().unwrap();
        let run: lanting_types::RunId = "00000000-0000-0000-0000-000000000004".parse().unwrap();
        let output = tool
            .execute(
                &ToolContext {
                    tenant_id: tenant,
                    space_id: space,
                    session_id: session,
                    run_id: run,
                    user_id: None,
                    agent_id: None,
                    computer_id: None,
                    workspace_root: None,
                    permission_mode: "request".to_owned(),
                },
                serde_json::json!({"prompt": "a fox running through snow"}),
            )
            .await
            .unwrap();
        assert!(!output.is_error);
        assert_eq!(output.video_urls, vec!["/media/video-token"]);
        assert!(output.image_urls.is_empty());
        assert!(output.content.contains("\"seconds\":8"));
        let published = publisher.published.lock().unwrap();
        assert_eq!(published.len(), 1);
        assert_eq!(published[0].mime, "video/mp4");
        assert_eq!(published[0].bytes, vec![0, 1, 2, 3]);
        assert_eq!(published[0].provider, "openai");
        assert_eq!(published[0].provider_id.as_deref(), Some("video_job_1"));
        assert_eq!(published[0].model, "sora-2");
    }

    #[tokio::test]
    async fn video_remix_tool_publishes_remixed_clip() {
        let publisher = Arc::new(RecordingPublisher::default());
        let tool = RemixVideoTool::with_publisher(Arc::new(VideoResolver), publisher.clone());
        let output = tool
            .execute(
                &ToolContext {
                    tenant_id: tenant_id(1),
                    space_id: "00000000-0000-0000-0000-000000000002".parse().unwrap(),
                    session_id: "00000000-0000-0000-0000-000000000003".parse().unwrap(),
                    run_id: "00000000-0000-0000-0000-000000000004".parse().unwrap(),
                    user_id: None,
                    agent_id: None,
                    computer_id: None,
                    workspace_root: None,
                    permission_mode: "request".to_owned(),
                },
                serde_json::json!({
                    "prompt": "make it rain",
                    "video_id": "video_123",
                }),
            )
            .await
            .unwrap();
        assert!(!output.is_error);
        assert_eq!(output.video_urls, vec!["/media/video-token"]);
        assert!(output.content.contains("\"status\":\"remixed\""));
        assert!(output.content.contains("video_remixed"));
        let published = publisher.published.lock().unwrap();
        assert_eq!(published.len(), 1);
        assert_eq!(published[0].bytes, vec![4, 5, 6, 7]);
        assert_eq!(published[0].provider_id.as_deref(), Some("video_remixed"));
    }

    #[tokio::test]
    async fn video_storyboard_tool_publishes_each_scene() {
        let publisher = Arc::new(RecordingPublisher::default());
        let tool = VideoStoryboardTool::with_publisher(Arc::new(VideoResolver), publisher.clone());
        let output = tool
            .execute(
                &ToolContext {
                    tenant_id: tenant_id(1),
                    space_id: "00000000-0000-0000-0000-000000000002".parse().unwrap(),
                    session_id: "00000000-0000-0000-0000-000000000003".parse().unwrap(),
                    run_id: "00000000-0000-0000-0000-000000000004".parse().unwrap(),
                    user_id: None,
                    agent_id: None,
                    computer_id: None,
                    workspace_root: None,
                    permission_mode: "request".to_owned(),
                },
                serde_json::json!({
                    "scenes": [
                        {"prompt": "a fox wakes up"},
                        {"prompt": "the fox runs through snow"}
                    ]
                }),
            )
            .await
            .unwrap();
        assert!(!output.is_error);
        assert_eq!(output.video_urls.len(), 2);
        assert!(output.content.contains("\"status\":\"storyboard\""));
        assert!(output.content.contains("\"count\":2"));
        assert_eq!(publisher.published.lock().unwrap().len(), 2);
    }

    struct EditProvider;

    #[async_trait::async_trait]
    impl ModelProvider for EditProvider {
        fn name(&self) -> &'static str {
            "openai"
        }

        fn capabilities(&self, _model: &str) -> lanting_provider::ModelCapabilities {
            lanting_provider::ModelCapabilities::conservative()
        }

        async fn stream_chat(
            &self,
            _req: ChatRequest,
        ) -> Result<lanting_provider::EventStream, lanting_provider::ProviderError> {
            Err(lanting_provider::ProviderError::Unsupported(
                "not used".to_owned(),
            ))
        }

        async fn embed(
            &self,
            _req: lanting_provider::EmbedRequest,
        ) -> Result<Vec<Vec<f32>>, lanting_provider::ProviderError> {
            Err(lanting_provider::ProviderError::Unsupported(
                "not used".to_owned(),
            ))
        }

        async fn edit_image(
            &self,
            req: EditImageRequest,
        ) -> Result<lanting_provider::ImageResponse, lanting_provider::ProviderError> {
            assert_eq!(req.prompt, "add a hat");
            assert_eq!(req.images.len(), 1);
            assert_eq!(req.images[0].bytes, vec![1, 2, 3]);
            Ok(lanting_provider::ImageResponse {
                images: vec![lanting_provider::GeneratedImage {
                    url: None,
                    b64_json: Some("Rk9Y".to_owned()),
                }],
                revised_prompt: Some("a fox with a hat".to_owned()),
            })
        }
    }

    struct EditResolver;

    #[async_trait::async_trait]
    impl ModelProviderResolver for EditResolver {
        async fn resolve(
            &self,
            _tenant_id: TenantId,
            _space_id: SpaceId,
            _actor_user_id: Option<UserId>,
            _model: &str,
        ) -> Result<Arc<dyn ModelProvider>, String> {
            Ok(Arc::new(EditProvider))
        }
    }

    #[tokio::test]
    async fn edit_image_tool_returns_inline_edited_image() {
        let tool = EditImageTool::with_provider(Arc::new(EditResolver));
        let output = tool
            .execute(
                &ToolContext {
                    tenant_id: tenant_id(1),
                    space_id: "00000000-0000-0000-0000-000000000002".parse().unwrap(),
                    session_id: "00000000-0000-0000-0000-000000000003".parse().unwrap(),
                    run_id: "00000000-0000-0000-0000-000000000004".parse().unwrap(),
                    user_id: None,
                    agent_id: None,
                    computer_id: None,
                    workspace_root: None,
                    permission_mode: "request".to_owned(),
                },
                serde_json::json!({
                    "prompt": "add a hat",
                    "image": "data:image/png;base64,AQID",
                }),
            )
            .await
            .unwrap();
        assert!(!output.is_error);
        assert_eq!(output.image_urls, vec!["data:image/png;base64,Rk9Y"]);
        assert!(output.content.contains("a fox with a hat"));
    }

    fn hook_context(event: HookEvent) -> HookContext {
        HookContext {
            tenant_id: tenant_id(1),
            space_id: "00000000-0000-0000-0000-000000000002".parse().unwrap(),
            session_id: "00000000-0000-0000-0000-000000000003".parse().unwrap(),
            run_id: "00000000-0000-0000-0000-000000000004".parse().unwrap(),
            user_id: None,
            agent_id: None,
            computer_id: None,
            model: "gpt-5".to_owned(),
            event,
            prompt: None,
            tool_name: None,
            tool_call_id: None,
            tool_input: None,
            tool_response: None,
            last_assistant_message: None,
            stop_hook_active: false,
        }
    }

    fn hook_row(event: &str, matcher: &str) -> lanting_store::AgentHookRow {
        lanting_store::AgentHookRow {
            id: uuid::Uuid::new_v4(),
            tenant_id: tenant_id(1),
            space_id: "00000000-0000-0000-0000-000000000002".parse().unwrap(),
            name: "policy".to_owned(),
            event: event.to_owned(),
            matcher: matcher.to_owned(),
            handler_type: "mcp_tool".to_owned(),
            server_name: Some("scanner".to_owned()),
            tool_name: Some("scan".to_owned()),
            command: None,
            input_template: serde_json::json!({}),
            timeout_secs: 30,
            enabled: true,
            created_by_user_id: "00000000-0000-0000-0000-000000000005".parse().unwrap(),
            created_at: chrono::Utc::now(),
            updated_at: chrono::Utc::now(),
        }
    }

    #[test]
    fn hook_templates_expand_typed_fields_and_embedded_values() {
        let payload = serde_json::json!({
            "tool_input": {"path": "src/main.rs", "count": 3},
            "turn_id": "turn-1"
        });
        let template = serde_json::json!({
            "path": "${tool_input.path}",
            "count": "${tool_input.count}",
            "message": "scan ${tool_input.path} for ${turn_id}",
            "nested": [{"missing": "${tool_input.missing}"}]
        });
        let expanded = expand_hook_template(&template, &payload);
        assert_eq!(expanded["path"], serde_json::json!("src/main.rs"));
        assert_eq!(expanded["count"], serde_json::json!(3));
        assert_eq!(
            expanded["message"],
            serde_json::json!("scan src/main.rs for turn-1")
        );
        assert_eq!(expanded["nested"][0]["missing"], serde_json::Value::Null);
    }

    #[test]
    fn hook_outputs_support_block_rewrite_context_and_stop() {
        let denied = parse_hook_output(
            HookEvent::PreToolUse,
            serde_json::json!({
                "hookSpecificOutput": {
                    "hookEventName": "PreToolUse",
                    "permissionDecision": "deny",
                    "permissionDecisionReason": "generated files are protected",
                    "additionalContext": "Use the source file instead."
                }
            }),
        );
        assert!(denied.blocked);
        assert_eq!(
            denied.reason.as_deref(),
            Some("generated files are protected")
        );
        assert_eq!(denied.additional_context.len(), 1);

        let rewritten = parse_hook_output(
            HookEvent::PreToolUse,
            serde_json::json!({
                "hookSpecificOutput": {
                    "permissionDecision": "allow",
                    "updatedInput": {"command": "echo safe"}
                }
            }),
        );
        assert_eq!(
            rewritten.updated_input,
            Some(serde_json::json!({"command": "echo safe"}))
        );

        let stopped = parse_hook_output(
            HookEvent::Stop,
            serde_json::json!({"continue": false, "stopReason": "done"}),
        );
        assert!(stopped.stop);
        assert_eq!(stopped.reason.as_deref(), Some("done"));

        let mcp = hook_result_from_mcp(
            HookEvent::PostToolUse,
            serde_json::json!({
                "content": [{"type": "text", "text": "ignored"}],
                "structuredContent": {
                    "decision": "block",
                    "reason": "review failed",
                    "hookSpecificOutput": {"additionalContext": "Fix the warning."}
                },
                "isError": false
            }),
        );
        assert!(mcp.blocked);
        assert_eq!(mcp.reason.as_deref(), Some("review failed"));
        assert_eq!(mcp.additional_context, vec!["Fix the warning."]);
    }

    #[test]
    fn hook_matchers_support_tool_aliases_and_ignore_invalid_regex() {
        let mut context = hook_context(HookEvent::PreToolUse);
        context.tool_name = Some("computer_exec".to_owned());
        assert!(hook_matches(&hook_row("PreToolUse", "^Bash$"), &context));
        assert!(hook_matches(
            &hook_row("PreToolUse", "computer_.*"),
            &context
        ));
        assert!(!hook_matches(&hook_row("PreToolUse", "["), &context));
        assert!(hook_matches(
            &hook_row("Stop", "["),
            &hook_context(HookEvent::Stop)
        ));
    }

    #[tokio::test]
    async fn managed_mcp_hook_invokes_configured_tool_and_parses_denial() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind hook MCP server");
        let address = listener.local_addr().expect("hook MCP server address");
        let app = axum::Router::new().route(
            "/mcp",
            axum::routing::post(
                |axum::Json(body): axum::Json<serde_json::Value>| async move {
                    assert_eq!(body["method"], serde_json::json!("tools/call"));
                    assert_eq!(body["params"]["name"], serde_json::json!("scan"));
                    assert_eq!(
                        body["params"]["arguments"]["command"],
                        serde_json::json!("rm -rf build")
                    );
                    axum::Json(serde_json::json!({
                        "jsonrpc": "2.0",
                        "id": body["id"],
                        "result": {
                            "content": [{"type": "text", "text": "blocked"}],
                            "structuredContent": {
                                "hookSpecificOutput": {
                                    "hookEventName": "PreToolUse",
                                    "permissionDecision": "deny",
                                    "permissionDecisionReason": "destructive command"
                                }
                            },
                            "isError": false
                        }
                    }))
                },
            ),
        );
        tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        let mut hook = hook_row("PreToolUse", "^Bash$");
        hook.input_template = serde_json::json!({"command": "${tool_input.command}"});
        let server = HookMcpServer {
            name: "scanner".to_owned(),
            client: Arc::new(HttpMcpClient::new(format!("http://{address}/mcp"), None)),
            allowed_tools: vec!["scan".to_owned()],
        };
        let mut context = hook_context(HookEvent::PreToolUse);
        context.tool_name = Some("computer_exec".to_owned());
        context.tool_input = Some(serde_json::json!({"command": "rm -rf build"}));
        let payload = hook_payload(&context);
        let result = execute_mcp_hook(&hook, &[server], &payload, &context).await;
        assert!(result.blocked);
        assert_eq!(result.reason.as_deref(), Some("destructive command"));
        assert!(result.failures.is_empty());
    }

    #[tokio::test]
    async fn managed_command_hook_posts_event_stdin_and_honors_output_contracts() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind hook computerd");
        let address = listener.local_addr().expect("hook computerd address");
        let app = axum::Router::new().route(
            "/computers/{computer_id}/exec",
            axum::routing::post(
                |axum::Json(request): axum::Json<lanting_computerd::ops::ExecRequest>| async move {
                    let payload: serde_json::Value =
                        serde_json::from_str(request.stdin.as_deref().expect("hook stdin"))
                            .expect("hook stdin JSON");
                    assert_eq!(
                        payload["hook_event_name"],
                        serde_json::json!("PreToolUse")
                    );
                    assert_eq!(payload["tool_name"], serde_json::json!("computer_exec"));
                    assert_eq!(
                        payload["tool_input"]["command"],
                        serde_json::json!("rm -rf build")
                    );
                    if request.command == "block-command" {
                        axum::Json(lanting_computerd::ops::ExecResponse {
                            stdout: String::new(),
                            stderr: "blocked by command policy".to_owned(),
                            exit_code: Some(2),
                            stdout_truncated: false,
                            stderr_truncated: false,
                        })
                    } else {
                        axum::Json(lanting_computerd::ops::ExecResponse {
                            stdout: serde_json::json!({
                                "hookSpecificOutput": {
                                    "hookEventName": "PreToolUse",
                                    "permissionDecision": "deny",
                                    "permissionDecisionReason": "command policy rejected the tool call"
                                }
                            })
                            .to_string(),
                            stderr: String::new(),
                            exit_code: Some(0),
                            stdout_truncated: false,
                            stderr_truncated: false,
                        })
                    }
                },
            ),
        );
        tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        let mut hook = hook_row("PreToolUse", "^Bash$");
        hook.handler_type = "command".to_owned();
        hook.server_name = None;
        hook.tool_name = None;
        hook.command = Some("policy-command".to_owned());
        let mut context = hook_context(HookEvent::PreToolUse);
        context.computer_id = Some(ComputerId::new(uuid::Uuid::from_u128(0xabc)));
        context.tool_name = Some("computer_exec".to_owned());
        context.tool_input = Some(serde_json::json!({"command": "rm -rf build"}));
        let payload = hook_payload(&context);
        let url = format!("http://{address}/computers/{{computer_id}}");

        let http = reqwest::Client::new();
        let denied = execute_command_hook(&hook, &payload, &context, &url, &http).await;
        assert!(denied.blocked);
        assert_eq!(
            denied.reason.as_deref(),
            Some("command policy rejected the tool call")
        );
        assert!(denied.failures.is_empty());

        hook.command = Some("block-command".to_owned());
        let blocked = execute_command_hook(&hook, &payload, &context, &url, &http).await;
        assert!(blocked.blocked);
        assert_eq!(blocked.reason.as_deref(), Some("blocked by command policy"));
        assert!(blocked.failures.is_empty());
    }

    #[test]
    fn project_doc_filenames_keep_safe_fallbacks_and_precedence() {
        let parsed = parse_project_doc_filenames(Some(
            "TEAM_GUIDE.md, ../secret, AGENTS.md, TEAM_GUIDE.md, nested/file.md, bad\0name, ",
        ));
        assert_eq!(parsed, vec!["TEAM_GUIDE.md", "AGENTS.md"]);
        assert_eq!(
            project_doc_filenames(&parsed),
            vec!["AGENTS.override.md", "AGENTS.md", "TEAM_GUIDE.md"]
        );
    }

    #[test]
    fn project_doc_truncation_respects_utf8_boundaries() {
        assert_eq!(truncate_utf8_bytes("aé", 2), "a");
        assert_eq!(truncate_utf8_bytes("aé", 3), "aé");
        assert_eq!(truncate_utf8_bytes("plain", 32), "plain");
    }

    #[tokio::test]
    async fn repository_guidance_skips_empty_override_and_uses_fallback_name() {
        use axum::response::IntoResponse;

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind repository guidance server");
        let address = listener.local_addr().expect("repository guidance address");
        let app = axum::Router::new().route(
            "/computers/{computer_id}/fs/read",
            axum::routing::get(
                |axum::extract::Query(query): axum::extract::Query<
                    HashMap<String, String>,
                >| async move {
                    let path = query.get("path").cloned().unwrap_or_default();
                    if path == "AGENTS.override.md" {
                        return (
                            axum::http::StatusCode::OK,
                            axum::Json(lanting_computerd::ops::FsContent {
                                path,
                                content: " \n ".to_owned(),
                                size: 3,
                            }),
                        )
                            .into_response();
                    }
                    if path == "TEAM_GUIDE.md" {
                        return (
                            axum::http::StatusCode::OK,
                            axum::Json(lanting_computerd::ops::FsContent {
                                path,
                                content: "Run the focused test suite before committing.".to_owned(),
                                size: 46,
                            }),
                        )
                            .into_response();
                    }
                    (
                        axum::http::StatusCode::NOT_FOUND,
                        axum::Json(serde_json::json!({
                            "code": "not_found",
                            "message": "missing"
                        })),
                    )
                        .into_response()
                },
            ),
        );
        tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        let base = format!(
            "http://{address}/computers/{}",
            uuid::Uuid::from_u128(0xabc)
        );
        let filenames = project_doc_filenames(&["TEAM_GUIDE.md".to_owned()]);
        let doc = fetch_project_doc(&reqwest::Client::new(), &base, &filenames, 32_768)
            .await
            .expect("repository guidance");
        assert_eq!(doc.path, "TEAM_GUIDE.md");
        assert_eq!(doc.content, "Run the focused test suite before committing.");
    }

    #[tokio::test]
    async fn command_rules_load_from_workspace_and_map_to_approval_policy() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind command rules server");
        let address = listener.local_addr().expect("command rules address");
        let app =
            axum::Router::new()
                .route(
                    "/computers/{computer_id}/fs",
                    axum::routing::get(
                        |axum::extract::Query(query): axum::extract::Query<
                            HashMap<String, String>,
                        >| async move {
                            assert_eq!(query.get("path").map(String::as_str), Some(".codex/rules"));
                            axum::Json(lanting_computerd::ops::FsListing {
                                path: ".codex/rules".to_owned(),
                                entries: vec![
                                    lanting_computerd::ops::FsEntry {
                                        name: "bad.rules".to_owned(),
                                        kind: "file".to_owned(),
                                        size: 12,
                                    },
                                    lanting_computerd::ops::FsEntry {
                                        name: "default.rules".to_owned(),
                                        kind: "file".to_owned(),
                                        size: 512,
                                    },
                                    lanting_computerd::ops::FsEntry {
                                        name: "ignored.txt".to_owned(),
                                        kind: "file".to_owned(),
                                        size: 10,
                                    },
                                    lanting_computerd::ops::FsEntry {
                                        name: "nested.rules".to_owned(),
                                        kind: "directory".to_owned(),
                                        size: 0,
                                    },
                                ],
                            })
                        },
                    ),
                )
                .route(
                    "/computers/{computer_id}/fs/read",
                    axum::routing::get(
                        |axum::extract::Query(query): axum::extract::Query<
                            HashMap<String, String>,
                        >| async move {
                            let path = query.get("path").cloned().unwrap_or_default();
                            let content = if path.ends_with("default.rules") {
                                r#"
                                prefix_rule(pattern = ["git", "add"], decision = "allow")
                                prefix_rule(pattern = ["git", "status"], decision = "allow")
                                prefix_rule(
                                    pattern = ["git", "push"],
                                    decision = "forbidden",
                                    justification = "push requires a reviewed branch",
                                )
                                prefix_rule(pattern = ["git", "reset"], decision = "prompt")
                            "#
                            } else {
                                "prefix_rule("
                            };
                            axum::Json(lanting_computerd::ops::FsContent {
                                path,
                                content: content.to_owned(),
                                size: content.len(),
                            })
                        },
                    ),
                );
        tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        let loader = CommandRuleLoader::new(format!("http://{address}/computers/{{computer_id}}"));
        let rules = loader
            .load(ComputerId::new(uuid::Uuid::from_u128(0xabc)))
            .await;
        assert_eq!(rules.len(), 4);

        let pushed =
            command_rule_approval(ApprovalPolicy::Ask, "git push origin main", rules.as_ref());
        assert_eq!(pushed.policy, ApprovalPolicy::Deny);
        assert_eq!(
            pushed.reason.as_deref(),
            Some("push requires a reviewed branch")
        );
        assert_eq!(
            command_rule_approval(ApprovalPolicy::Ask, "git status --short", rules.as_ref()).policy,
            ApprovalPolicy::Auto
        );
        assert_eq!(
            command_rule_approval(ApprovalPolicy::Ask, "git reset --hard", rules.as_ref()).policy,
            ApprovalPolicy::Ask
        );
        assert_eq!(
            command_rule_approval(
                ApprovalPolicy::Ask,
                "git add . && git status --short",
                rules.as_ref()
            )
            .policy,
            ApprovalPolicy::Auto
        );
        assert_eq!(
            command_rule_approval(
                ApprovalPolicy::Ask,
                "git add . && rm -rf build",
                rules.as_ref()
            )
            .policy,
            ApprovalPolicy::Ask
        );
    }

    #[test]
    fn scheduled_tasks_follow_the_workspace_default_model_hierarchy() {
        assert_eq!(
            scheduled_task_model(
                Some("task-model"),
                Some("project-model"),
                Some("workspace-model"),
                "deployment-model",
            ),
            "task-model"
        );
        assert_eq!(
            scheduled_task_model(
                None,
                Some("project-model"),
                Some("workspace-model"),
                "deployment-model",
            ),
            "project-model"
        );
        assert_eq!(
            scheduled_task_model(None, None, Some("workspace-model"), "deployment-model"),
            "workspace-model"
        );
        assert_eq!(
            scheduled_task_model(None, None, None, "deployment-model"),
            "deployment-model"
        );
    }

    #[tokio::test]
    async fn scheduled_task_uses_bound_session_project_default() {
        let Some(url) = std::env::var("LANTING_TEST_DATABASE_URL")
            .ok()
            .filter(|value| !value.trim().is_empty())
        else {
            println!(
                "skipping: set LANTING_TEST_DATABASE_URL to run scheduled task inheritance test"
            );
            return;
        };
        let store = Store::connect(&url).await.expect("connect test database");
        let tenant = TenantId::new(uuid::Uuid::new_v4());
        let suffix = uuid::Uuid::new_v4();
        let mut tx = store.begin_tenant(tenant).await.expect("begin tenant");
        lanting_store::tenants::create(&mut tx, &format!("task-{tenant}"), "Task Worker")
            .await
            .expect("create tenant");
        let space = lanting_store::spaces::create(&mut tx, "General")
            .await
            .expect("create space");
        let user = lanting_store::users::upsert_by_email(
            &mut tx,
            &format!("task-worker-{suffix}@example.invalid"),
            "Task Worker",
        )
        .await
        .expect("create user");
        let project = projects::create(
            &mut tx,
            projects::NewProject {
                space_id: space.id,
                name: "Scheduled project",
                instructions: "",
                default_model: Some("project-default-model"),
                repository_url: None,
                visibility: "space",
                created_by_user_id: Some(user.id),
            },
        )
        .await
        .expect("create project");
        let session = sessions::create(
            &mut tx,
            sessions::NewSession {
                space_id: space.id,
                project_id: Some(project.id),
                title: "Scheduled session",
                temporary: false,
                group_chat: false,
                created_by_user_id: Some(user.id),
            },
        )
        .await
        .expect("create session");
        let task = tasks::create(
            &mut tx,
            tasks::NewTask {
                space_id: space.id,
                project_id: None,
                session_id: Some(session.id),
                agent_id: None,
                user_id: Some(user.id),
                name: "Project model task",
                prompt: "Use the bound session project",
                model: None,
                schedule: lanting_store::schedule::ScheduleSpec {
                    kind: lanting_store::schedule::ScheduleKind::Once,
                    timezone: "UTC".to_owned(),
                    interval_minutes: None,
                    run_time: None,
                    weekdays: Vec::new(),
                    day_of_month: None,
                    run_at: Some(chrono::Utc::now() + chrono::Duration::milliseconds(200)),
                },
                source_kind: "task",
                enabled: true,
            },
        )
        .await
        .expect("create task");
        tx.commit().await.expect("commit fixture");

        tokio::time::sleep(Duration::from_millis(300)).await;
        enqueue_due_tasks(&store, &[tenant], "deployment-default").await;

        let mut tx = store.begin_tenant(tenant).await.expect("begin inspect");
        let updated = tasks::get(&mut tx, task.id).await.expect("load task");
        let run = runs::get(&mut tx, updated.last_run_id.expect("task run"))
            .await
            .expect("load task run");
        assert_eq!(run.session_id, session.id);
        assert_eq!(run.model, "project-default-model");
        tx.commit().await.expect("commit inspect");
    }

    struct SummaryResolver;

    #[async_trait::async_trait]
    impl ModelProviderResolver for SummaryResolver {
        async fn resolve(
            &self,
            _tenant_id: TenantId,
            _space_id: SpaceId,
            _actor_user_id: Option<UserId>,
            _model: &str,
        ) -> Result<Arc<dyn ModelProvider>, String> {
            Ok(Arc::new(MockProvider::new(vec![ScriptedTurn::text(
                "updated rolling summary",
            )])))
        }
    }

    #[tokio::test]
    async fn rolling_summary_advances_by_the_summarized_message_count() {
        let Some(url) = std::env::var("LANTING_TEST_DATABASE_URL")
            .ok()
            .filter(|value| !value.trim().is_empty())
        else {
            println!("skipping: set LANTING_TEST_DATABASE_URL to run rolling summary test");
            return;
        };
        let store = Store::connect(&url).await.expect("connect test database");
        let tenant = TenantId::new(uuid::Uuid::new_v4());
        let mut tx = store.begin_tenant(tenant).await.expect("begin tenant");
        lanting_store::tenants::create(&mut tx, &format!("summary-{tenant}"), "Summary Worker")
            .await
            .expect("create tenant");
        let space = lanting_store::spaces::create(&mut tx, "General")
            .await
            .expect("create space");
        let session = sessions::create(
            &mut tx,
            sessions::NewSession {
                space_id: space.id,
                project_id: None,
                title: "Summary session",
                temporary: false,
                group_chat: false,
                created_by_user_id: None,
            },
        )
        .await
        .expect("create session");
        for index in 0..30 {
            messages::insert(
                &mut tx,
                messages::NewMessage {
                    session_id: session.id,
                    role: if index % 2 == 0 {
                        Role::User
                    } else {
                        Role::Assistant
                    },
                    parts: &[lanting_types::Part::Text {
                        text: format!("message-{index}"),
                    }],
                    run_id: None,
                },
            )
            .await
            .expect("insert message");
        }
        tx.commit().await.expect("commit fixture");

        refresh_summary(
            &store,
            &SummaryResolver,
            tenant,
            space.id,
            session.id,
            "mock-model",
        )
        .await;
        let mut tx = store.begin_tenant(tenant).await.expect("begin inspect");
        let first = integrations::get_summary(&mut tx, session.id)
            .await
            .expect("load summary")
            .expect("stored summary");
        assert_eq!(first.covered_messages, 24);
        for index in 30..32 {
            messages::insert(
                &mut tx,
                messages::NewMessage {
                    session_id: session.id,
                    role: Role::User,
                    parts: &[lanting_types::Part::Text {
                        text: format!("message-{index}"),
                    }],
                    run_id: None,
                },
            )
            .await
            .expect("append message");
        }
        tx.commit().await.expect("commit appended messages");

        refresh_summary(
            &store,
            &SummaryResolver,
            tenant,
            space.id,
            session.id,
            "mock-model",
        )
        .await;
        let mut tx = store
            .begin_tenant(tenant)
            .await
            .expect("begin final inspect");
        let second = integrations::get_summary(&mut tx, session.id)
            .await
            .expect("load updated summary")
            .expect("stored updated summary");
        assert_eq!(second.covered_messages, 32);
        tx.commit().await.expect("commit final inspect");
    }
}
