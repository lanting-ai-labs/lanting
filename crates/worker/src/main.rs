//! Entry point of the lanting worker.
//!
//! The worker claims queued runs of the dev tenant, executes them through
//! [`RunExecutor`] and backs off for 500 ms whenever the queue is empty. Ctrl-C
//! finishes the run in flight and then stops the loop.

use std::process::ExitCode;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use agent::{CancelRegistry, EventPublisher, MemoryPublisher, RedisPublisher, RunExecutor};
use auth::AuthConfig;
use config::Config;
use provider::{MockProvider, ModelProvider, OpenAiProvider, ScriptedTurn};
use store::{RunRow, Store, provisioning, runs};
use tracing_subscriber::EnvFilter;
use types::TenantId;

/// How long the worker idles when the queue is empty.
const IDLE_BACKOFF: Duration = Duration::from_millis(500);

/// Environment variable holding the upstream API key; when unset the worker
/// runs against the offline mock provider.
const ENV_OPENAI_API_KEY: &str = "LANTING_OPENAI_API_KEY";
/// Environment variable overriding the upstream base URL.
const ENV_OPENAI_BASE_URL: &str = "LANTING_OPENAI_BASE_URL";
/// Placeholder upstream used when only the API key is configured.
const DEFAULT_OPENAI_BASE_URL: &str = OpenAiProvider::DEFAULT_BASE_URL;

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
            eprintln!("lanting worker: could not connect to the database at LANTING_DATABASE_URL: {err}");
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
    let executor = RunExecutor::new(provider, publisher, cancel);

    tracing::info!(tenant_id = %tenant_id, provider = provider_name, "lanting worker started");

    // A dedicated task flips the flag so a run in flight is never interrupted.
    let shutdown = Arc::new(AtomicBool::new(false));
    {
        let flag = shutdown.clone();
        tokio::spawn(async move {
            if tokio::signal::ctrl_c().await.is_ok() {
                tracing::info!("shutdown signal received; finishing the current run");
                flag.store(true, Ordering::SeqCst);
            }
        });
    }

    while !shutdown.load(Ordering::SeqCst) {
        match claim_next(&store, tenant_id).await {
            Ok(Some(run)) => execute(&executor, &store, &run, tenant_id).await,
            Ok(None) => tokio::time::sleep(IDLE_BACKOFF).await,
            Err(err) => {
                tracing::warn!(error = %err, "could not claim a run");
                tokio::time::sleep(IDLE_BACKOFF).await;
            }
        }
    }

    tracing::info!("lanting worker stopped");
    ExitCode::SUCCESS
}

/// Claims the oldest queued run of `tenant_id`, if any.
async fn claim_next(
    store: &Store,
    tenant_id: TenantId,
) -> Result<Option<RunRow>, store::StoreError> {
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
/// TODO(M1): move the provider settings into `config::Config` and pick the
/// provider per run from the run's model.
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
