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

use lanting_agent::{
    CancelRegistry, EventPublisher, MemoryPublisher, Quota, RedisPublisher, RunExecutor,
};
use lanting_auth::AuthConfig;
use lanting_config::Config;
use lanting_knowledge::{IngestOptions, S3Store, extract_text, ingest_document};
use lanting_mcp::{CompositeTools, HttpMcpClient, McpToolset};
use lanting_provider::{MockProvider, ModelProvider, OpenAiProvider, ScriptedTurn};
use lanting_skills::SkillRegistry;
use lanting_store::{ComputerId, ComputerState, computers};
use lanting_store::{DocumentWithContent, RunRow, Store, documents, provisioning, runs, usage};
use lanting_tools::{ToolExecutor, ToolRegistry};
use lanting_types::{SpaceId, TenantId};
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
    let tools = ToolRegistry::new()
        .with_computer_tools(computerd_url)
        .with_team_tools(store.clone());
    let tools = if let Ok(directory) = std::env::var("LANTING_SKILLS_DIR") {
        let mut skills = SkillRegistry::new();
        match skills.import_repository(directory.trim()) {
            Ok(count) => {
                tracing::info!(count, "loaded skills");
                tools.with_skills(Arc::new(skills))
            }
            Err(err) => {
                tracing::warn!(error = %err, "could not import skills directory");
                tools
            }
        }
    } else {
        tools
    };
    let tools = build_tool_executor(Arc::new(tools)).await;
    let executor = RunExecutor::new(provider, publisher, cancel)
        .with_tools(tools)
        .with_computer_id(computer_id);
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
        embedder,
        S3Store::from_env(),
        shutdown.clone(),
    ));

    while !shutdown.load(Ordering::SeqCst) {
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

        match claim_next(&store, tenant_id).await {
            Ok(Some(run)) => execute(&executor, &store, &run, tenant_id).await,
            Ok(None) => tokio::time::sleep(IDLE_BACKOFF).await,
            Err(err) => {
                tracing::warn!(error = %err, "could not claim a run");
                tokio::time::sleep(IDLE_BACKOFF).await;
            }
        }
    }

    // Let the document in flight finish before the process exits.
    if let Err(err) = ingest.await {
        tracing::error!(error = %err, "the ingestion loop panicked");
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

async fn build_tool_executor(local: Arc<ToolRegistry>) -> Arc<dyn ToolExecutor> {
    let mut executors: Vec<Arc<dyn ToolExecutor>> = vec![local];
    let Ok(raw) = std::env::var("LANTING_MCP_SERVERS") else {
        return executors.remove(0);
    };
    let servers: Vec<McpServerConfig> = match serde_json::from_str(&raw) {
        Ok(servers) => servers,
        Err(err) => {
            tracing::warn!(error = %err, "ignoring invalid LANTING_MCP_SERVERS JSON");
            return executors.remove(0);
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
    if executors.len() == 1 {
        executors.remove(0)
    } else {
        Arc::new(CompositeTools::new(executors))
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
async fn execute(executor: &RunExecutor, store: &Store, run: &RunRow, tenant_id: TenantId) {
    tracing::info!(run_id = %run.id, model = %run.model, "executing run");

    match executor.process(store, run.id, tenant_id).await {
        Ok(outcome) => tracing::info!(
            run_id = %run.id,
            status = ?outcome.status,
            events = outcome.events,
            "run finished"
        ),
        Err(err) => tracing::error!(run_id = %run.id, error = %err, "run execution failed"),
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
