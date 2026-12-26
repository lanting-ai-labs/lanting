//! Entry point of the lanting worker.
//!
//! The worker runs two independent loops over the dev tenant:
//!
//! * the **run loop** claims queued runs, executes them through
//!   [`RunExecutor`] and backs off for 500 ms whenever the queue is empty;
//! * the **ingestion loop** claims `pending` documents, chunks and embeds them
//!   through `lanting_knowledge::ingest_document` and flips them to `ready`
//!   (or `failed` with the error recorded), backing off the same way.
//!
//! The two loops are separate tasks sharing one shutdown flag: Ctrl-C finishes
//! the run and the document in flight and then stops both loops.

use std::process::ExitCode;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use futures_util::StreamExt;
use lanting_agent::{
    CancelRegistry, EventPublisher, MemoryPublisher, Quota, RedisPublisher, RunExecutor,
};
use lanting_auth::AuthConfig;
use lanting_config::Config;
use lanting_knowledge::{IngestOptions, S3Store, extract_text, ingest_document};
use lanting_mcp::{CompositeTools, HttpMcpClient, McpToolset, StdioMcpClient};
use lanting_provider::{
    ChatMessage, ChatRequest, MockProvider, ModelProvider, OpenAiProvider, ScriptedTurn,
    StreamEvent,
};
use lanting_skills::{Skill, SkillMetadata, SkillRegistry};
use lanting_store::crypto::Cipher;
use lanting_store::{
    ComputerId, ComputerState, DocumentWithContent, RunRow, Store, computers, documents,
    integrations, messages, provisioning, runs, usage,
};
use lanting_tools::{ApprovalPolicy, ToolExecutor, ToolRegistry};
use lanting_types::{Role, SpaceId, TenantId};
use serde::Deserialize;
use tracing_subscriber::EnvFilter;

/// How long the worker idles when the queue is empty.
const IDLE_BACKOFF: Duration = Duration::from_millis(500);

/// Environment variable holding the upstream API key; when unset the worker
/// runs against the offline mock provider.
const ENV_OPENAI_API_KEY: &str = "LANTING_OPENAI_API_KEY";
/// Environment variable overriding the upstream base URL.
const ENV_OPENAI_BASE_URL: &str = "LANTING_OPENAI_BASE_URL";
/// Placeholder upstream used when only the API key is configured.
const DEFAULT_OPENAI_BASE_URL: &str = OpenAiProvider::DEFAULT_BASE_URL;
const ENV_COMPUTERD_HTTP_URL: &str = "LANTING_COMPUTERD_HTTP_URL";
const DEFAULT_COMPUTERD_HTTP_URL: &str = "http://127.0.0.1:7777";
const ENV_MAX_CONCURRENT_RUNS: &str = "LANTING_MAX_CONCURRENT_RUNS";
const DEFAULT_MAX_CONCURRENT_RUNS: usize = 2;

#[tokio::main]
async fn main() -> ExitCode {
    let config = Config::from_env();
    init_tracing(&config.log_level);

    let auth_config = AuthConfig::from_env();
    auth_config.log_startup();
    let principal = auth_config.principal();
    // M0 has a single dev tenant; queue sharding across tenants is M1.
    let tenant_id = principal.tenant_id;

    let store = match Store::connect(&config.database_url).await {
        Ok(store) => store,
        Err(err) => {
            eprintln!(
                "lanting worker: could not connect to the database at LANTING_DATABASE_URL: {err}"
            );
            return ExitCode::from(1);
        }
    };

    // The worker executes runs of the dev tenant, so it makes sure the scope
    // exists before claiming the first run. The call is idempotent and safe to
    // race with the server's.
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

    let redis = open_redis(&config.redis_url).await;
    let publisher: Arc<dyn EventPublisher> = match &redis {
        Some(client) => Arc::new(RedisPublisher::new(client.clone())),
        None => Arc::new(MemoryPublisher::new()),
    };
    let cancel = Arc::new(CancelRegistry::new(redis.clone()));
    let provider = build_provider();
    let provider_name = provider.name();
    // The ingestion loop embeds through the same provider the run loop chats
    // with, so the handle is cloned before it is moved into the executor.
    let embedder = provider.clone();
    let computer_id = find_ready_computer(&store, tenant_id, principal.space_id).await;
    let computerd_url = std::env::var(ENV_COMPUTERD_HTTP_URL)
        .ok()
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(|| DEFAULT_COMPUTERD_HTTP_URL.to_owned());
    let skills = load_persisted_skills(&store, tenant_id, principal.space_id).await;
    let tools = ToolRegistry::new()
        .with_computer_tools(computerd_url)
        .with_team_tools(store.clone())
        .with_knowledge_search(store.clone(), Some(embedder.clone()));
    let tools = if let Ok(directory) = std::env::var("LANTING_SKILLS_DIR") {
        let mut registry = skills;
        match registry.import_repository(directory.trim()) {
            Ok(count) => {
                tracing::info!(count, "loaded skills");
                tools.with_skills(Arc::new(registry))
            }
            Err(err) => {
                tracing::warn!(error = %err, "could not import skills directory");
                tools
            }
        }
    } else {
        if skills.is_empty() {
            tools
        } else {
            tools.with_skills(Arc::new(skills))
        }
    };
    let tools = build_tool_executor(Arc::new(tools), &store, tenant_id, principal.space_id).await;
    let executor = Arc::new(
        RunExecutor::new(provider, publisher, cancel)
            .with_tools(tools)
            .with_computer_id(computer_id),
    );
    // Second line of defence for `LANTING_QUOTA_MAX_RUNS_PER_DAY`: the gateway
    // refuses to create a run over the limit, the worker refuses to claim one.
    let quota = Quota::from_env();

    // `LANTING_EMBEDDING_DIM` has to match the `vector(1536)` column of the
    // migration; a mismatch is not fatal here (the insert fails loudly per
    // document) but it is worth a startup warning.
    let embedding_dim = lanting_knowledge::warn_on_dimension_mismatch();

    tracing::info!(
        tenant_id = %tenant_id,
        provider = provider_name,
        max_runs_per_day = quota.max_runs_per_day(),
        embedding_dim,
        embedding_model = %lanting_knowledge::embedding_model(),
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
        tenant_id,
        embedder.clone(),
        S3Store::from_env(),
        shutdown.clone(),
    ));

    let max_concurrent = std::env::var(ENV_MAX_CONCURRENT_RUNS)
        .ok()
        .and_then(|value| value.trim().parse::<usize>().ok())
        .unwrap_or(DEFAULT_MAX_CONCURRENT_RUNS)
        .max(2);
    let permits = Arc::new(tokio::sync::Semaphore::new(max_concurrent));
    let mut tasks = tokio::task::JoinSet::new();

    while !shutdown.load(Ordering::SeqCst) {
        while let Some(result) = tasks.try_join_next() {
            if let Err(err) = result {
                tracing::error!(error = %err, "run task panicked");
            }
        }
        // M0: one space per tenant, so the space of the principal is the space
        // of every run `claim_next` can return (see `quota_allows`).
        if !quota.is_unlimited()
            && !quota_allows(&store, tenant_id, principal.space_id, quota).await
        {
            tracing::warn!(
                limit = quota.max_runs_per_day(),
                "daily run quota reached; not claiming a run"
            );
            tokio::time::sleep(IDLE_BACKOFF).await;
            continue;
        }

        let permit = match permits.clone().acquire_owned().await {
            Ok(permit) => permit,
            Err(_) => break,
        };
        match claim_next(&store, tenant_id).await {
            Ok(Some(run)) => {
                let executor = executor.clone();
                let store = store.clone();
                let provider = embedder.clone();
                tasks.spawn(async move {
                    let _permit = permit;
                    let outcome = execute(executor.as_ref(), &store, &run, tenant_id).await;
                    if outcome.is_some_and(|status| {
                        matches!(
                            status,
                            lanting_types::RunStatus::Completed
                                | lanting_types::RunStatus::Failed
                                | lanting_types::RunStatus::Cancelled
                        )
                    }) {
                        refresh_summary(
                            &store,
                            provider.as_ref(),
                            tenant_id,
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
    while let Some(result) = tasks.join_next().await {
        if let Err(err) = result {
            tracing::error!(error = %err, "run task panicked during shutdown");
        }
    }

    tracing::info!("lanting worker stopped");
    ExitCode::SUCCESS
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
) -> Arc<dyn ToolExecutor> {
    let mut executors: Vec<Arc<dyn ToolExecutor>> = vec![local];
    let persisted = match load_persisted_mcp_servers(store, tenant_id, space_id).await {
        Ok(servers) => servers,
        Err(err) => {
            tracing::warn!(error = %err, "could not load persisted MCP servers");
            Vec::new()
        }
    };
    for (name, client, allowed_tools, approval) in persisted {
        let set = Arc::new(McpToolset::new(name, client).with_policy(allowed_tools, approval));
        match set.tools().await {
            Ok(tools) => {
                tracing::info!(server = %set.specs().len(), count = tools.len(), "connected MCP server");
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
            match set.tools().await {
                Ok(tools) => {
                    tracing::info!(server = %set.specs().len(), count = tools.len(), "connected MCP server");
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
    let rows = integrations::worker_mcp_servers(&mut tx, space_id).await?;
    tx.commit().await?;
    let cipher = Cipher::from_env().ok();
    let mut clients = Vec::new();
    for server in rows {
        let bearer = match (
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
    let rows = match integrations::list_skills(&mut tx, space_id).await {
        Ok(rows) => rows,
        Err(err) => {
            tracing::warn!(error = %err, "could not load persisted skills");
            return registry;
        }
    };
    let _ = tx.commit().await;
    for row in rows.into_iter().filter(|row| row.enabled) {
        let skill = Skill {
            metadata: SkillMetadata {
                name: row.name,
                description: row.description,
                version: row.version,
                path: row.source_url.unwrap_or_default(),
                scripts: row.scripts,
                assets: row.assets,
                ui_package: row.ui_package,
            },
            body: row.body,
        };
        if let Err(err) = registry.register_skill(skill) {
            tracing::warn!(error = %err, "could not register persisted skill");
        }
    }
    registry
}

async fn refresh_summary(
    store: &Store,
    provider: &dyn ModelProvider,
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
    let messages =
        match messages::list_by_session(&mut tx, session_id, messages::MAX_LIST_LIMIT).await {
            Ok(messages) => messages,
            Err(err) => {
                tracing::warn!(error = %err, "could not load messages for session summary");
                return;
            }
        };
    let existing = match integrations::get_summary(&mut tx, session_id).await {
        Ok(summary) => summary,
        Err(err) => {
            tracing::warn!(error = %err, "could not load the existing session summary");
            return;
        }
    };
    let covered = existing
        .as_ref()
        .map(|row| row.covered_messages.max(0) as usize)
        .unwrap_or(0);
    if messages.len() < 12 || messages.len().saturating_sub(covered) < 8 {
        return;
    }
    let previous = existing
        .map(|row| row.summary)
        .unwrap_or_else(|| "none".to_owned());
    drop(tx);
    let transcript = messages
        .iter()
        .skip(covered)
        .take(24)
        .map(|message| {
            let text = message
                .parts
                .iter()
                .filter_map(|part| match part {
                    lanting_types::Part::Text { text } => Some(text.as_str()),
                    _ => None,
                })
                .collect::<Vec<_>>()
                .join("\n");
            format!("{:?}: {}", message.role, text)
        })
        .collect::<Vec<_>>()
        .join("\n\n");
    let request = ChatRequest {
        model: model.to_owned(),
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
        messages.len() as i32,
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
    tenant_id: TenantId,
    provider: Arc<dyn ModelProvider>,
    object_store: Option<S3Store>,
    shutdown: Arc<AtomicBool>,
) {
    let options = IngestOptions::default();

    while !shutdown.load(Ordering::SeqCst) {
        match claim_pending(&store, tenant_id).await {
            Ok(Some(document)) => {
                ingest_one(
                    &store,
                    tenant_id,
                    &document,
                    provider.as_ref(),
                    &options,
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

/// Whether `space_id` may still start a run today.
///
/// M0 assumption: a tenant owns a single space, so counting the runs of
/// `principal.space_id` counts exactly the runs [`claim_next`] hands out. Once
/// a tenant can own several spaces the quota has to be resolved per run
/// (run → session → space) instead; see the `TODO(M2)` on [`claim_next`].
///
/// A storage failure is treated as "allowed" with a warning: the gateway is
/// the primary quota gate, and a transient database error must not stall the
/// worker loop.
async fn quota_allows(store: &Store, tenant_id: TenantId, space_id: SpaceId, quota: Quota) -> bool {
    let (from, to) = Quota::today();
    let mut tx = match store.begin_tenant(tenant_id).await {
        Ok(tx) => tx,
        Err(err) => {
            tracing::warn!(error = %err, "could not open a transaction for the quota check");
            return true;
        }
    };

    match usage::count_runs(&mut tx, space_id, from, to).await {
        Ok(runs) => {
            if let Err(err) = tx.commit().await {
                tracing::warn!(error = %err, "could not commit the quota check");
            }
            !quota.exceeded(runs)
        }
        Err(err) => {
            tracing::warn!(error = %err, "could not count the runs of today for the quota check");
            true
        }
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

/// Claims the oldest queued run of `tenant_id`, if any.
///
/// The claim is tenant wide while [`quota_allows`] counts the runs of one
/// space; the two only agree under the M0 assumption of one space per tenant.
/// TODO(M2): resolve the quota per run (run → session → space) — claim per
/// space, or look up the space of the claimed run and requeue it when that
/// space is over quota — before a tenant can own more than one space.
async fn claim_next(
    store: &Store,
    tenant_id: TenantId,
) -> Result<Option<RunRow>, lanting_store::StoreError> {
    let mut tx = store.begin_tenant(tenant_id).await?;
    let run = runs::claim_next(&mut tx).await?;
    tx.commit().await?;

    Ok(run)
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

/// Builds the model provider.
///
/// `LANTING_OPENAI_API_KEY` (plus an optional `LANTING_OPENAI_BASE_URL`) selects the
/// OpenAI adapter. Without it the worker uses the offline [`MockProvider`], so
/// the whole pipeline can be exercised on a machine with no upstream access;
/// note that its script holds a single turn, so only the first run of such a
/// process succeeds.
///
/// TODO(M2): move the provider settings into `lanting_config::Config` and pick
/// the provider per run from the run's model. Today the provider is chosen once
/// at startup from the environment: model selection only lives in the client
/// (`ui.model`) and `POST /sessions/{id}/runs` does not accept a `model` yet.
fn build_provider() -> Arc<dyn ModelProvider> {
    let api_key = std::env::var(ENV_OPENAI_API_KEY)
        .ok()
        .filter(|value| !value.trim().is_empty());

    match api_key {
        Some(api_key) => {
            let base_url = std::env::var(ENV_OPENAI_BASE_URL)
                .ok()
                .filter(|value| !value.trim().is_empty())
                .unwrap_or_else(|| DEFAULT_OPENAI_BASE_URL.to_owned());
            tracing::info!(base_url = %base_url, "using the OpenAI compatible provider");
            Arc::new(OpenAiProvider::new(api_key, base_url))
        }
        None => {
            tracing::info!("LANTING_OPENAI_API_KEY is not set; using the offline mock provider");
            Arc::new(MockProvider::new(vec![ScriptedTurn::text(
                "lanting M0 dev worker: no upstream model is configured.",
            )]))
        }
    }
}
