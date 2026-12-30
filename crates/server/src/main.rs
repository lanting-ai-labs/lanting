//! Entry point of the lanting API server.
//!
//! Reads the configuration from the environment, connects to PostgreSQL,
//! builds the gateway router and serves it. A database that cannot be reached
//! is reported as a plain error message with exit code 1 — never a panic.

use std::process::ExitCode;
use std::sync::Arc;

use lanting_agent::{CancelRegistry, Quota};
use lanting_auth::{AuthConfig, AuthState};
use lanting_config::Config;
use lanting_gateway::{
    AppState, PgAccessTokenResolver, PgBackend, PgPrincipalResolver, build_router,
};
use lanting_store::{Store, provisioning};
use tracing_subscriber::EnvFilter;

/// Environment variable overriding the model new runs are created against.
const ENV_DEFAULT_MODEL: &str = "LANTING_DEFAULT_MODEL";

#[tokio::main]
async fn main() -> ExitCode {
    let config = Config::from_env();
    init_tracing(&config.log_level);

    let auth_config = AuthConfig::from_env();
    auth_config.log_startup();
    let principal = auth_config.principal();

    let store = match Store::connect(&config.database_url).await {
        Ok(store) => store,
        Err(err) => {
            eprintln!(
                "lanting server: could not connect to the database at LANTING_DATABASE_URL: {err}"
            );
            return ExitCode::from(1);
        }
    };

    // The dev principal is derived from the token, so the rows it points at
    // have to exist before the first `POST /sessions` hits the foreign key on
    // `sessions.space_id`. Provisioning is idempotent and never logs the token.
    if auth_config.oidc.is_none() {
        if lanting_auth::local_auth_enabled() {
            let email = std::env::var("LANTING_ADMIN_EMAIL").unwrap_or_default();
            let password = std::env::var("LANTING_ADMIN_PASSWORD").ok();
            let display_name = std::env::var("LANTING_ADMIN_DISPLAY_NAME")
                .unwrap_or_else(|_| "Administrator".to_owned());
            let workspace_name =
                std::env::var("LANTING_WORKSPACE_NAME").unwrap_or_else(|_| "Lanting".to_owned());
            match lanting_store::local_auth::ensure_local_admin(
                &store,
                principal.tenant_id,
                principal.space_id,
                &email,
                password.as_deref(),
                &display_name,
                &workspace_name,
            )
            .await
            {
                Ok(bootstrap) => {
                    tracing::info!(
                        tenant_id = %principal.tenant_id,
                        space_id = %principal.space_id,
                        admin_email = %email,
                        created = bootstrap.created,
                        must_change_password = bootstrap.must_change_password,
                        "ensured the local administrator account"
                    );
                }
                Err(err) => {
                    eprintln!("lanting server: could not bootstrap the local administrator: {err}");
                    return ExitCode::from(1);
                }
            }
        } else if let Err(err) = provisioning::ensure_dev_scope(
            &store,
            principal.tenant_id,
            principal.space_id,
            principal.user_id,
            principal.role,
        )
        .await
        {
            eprintln!(
                "lanting server: could not ensure the dev tenant, space and membership exist: {err}"
            );
            return ExitCode::from(1);
        } else {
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
    let cancel = Arc::new(CancelRegistry::new(redis.clone()));
    let resolver = Arc::new(PgPrincipalResolver::new(store.clone()));
    let access_tokens = Arc::new(PgAccessTokenResolver::new(store.clone()));
    let backend = Arc::new(PgBackend::new(store.clone()).with_model(default_model()));
    let quota = Quota::from_env();
    tracing::info!(
        max_runs_per_day = quota.max_runs_per_day(),
        "daily run quota"
    );
    let state = AppState::new(
        backend,
        AuthState::new(auth_config)
            .with_principal_resolver(resolver)
            .with_access_token_resolver(access_tokens),
        redis,
        cancel,
    )
    .with_quota(quota)
    .with_store(store);
    let router = build_router(state);

    let listener = match tokio::net::TcpListener::bind(&config.bind_addr).await {
        Ok(listener) => listener,
        Err(err) => {
            eprintln!("lanting server: could not bind {}: {err}", config.bind_addr);
            return ExitCode::from(1);
        }
    };

    tracing::info!(bind_addr = %config.bind_addr, "lanting server listening");

    match axum::serve(
        listener,
        router.into_make_service_with_connect_info::<std::net::SocketAddr>(),
    )
    .with_graceful_shutdown(shutdown_signal())
    .await
    {
        Ok(()) => {
            tracing::info!("lanting server stopped");
            ExitCode::SUCCESS
        }
        Err(err) => {
            eprintln!("lanting server: {err}");
            ExitCode::from(1)
        }
    }
}

/// Installs the tracing subscriber with the configured filter directive.
fn init_tracing(log_level: &str) {
    let filter = EnvFilter::try_new(log_level).unwrap_or_else(|_| EnvFilter::new("info"));
    let _ = tracing_subscriber::fmt().with_env_filter(filter).try_init();
}

/// The model new runs are created against.
fn default_model() -> String {
    std::env::var(ENV_DEFAULT_MODEL)
        .ok()
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(|| lanting_gateway::DEFAULT_MODEL.to_owned())
}

/// Opens the Redis client and checks that it is reachable.
///
/// Redis only carries the "a new event was appended" notification; without it
/// the gateway tails the event log by polling, so an unreachable Redis is a
/// warning rather than a startup failure.
async fn open_redis(redis_url: &str) -> Option<redis::Client> {
    let client = match redis::Client::open(redis_url) {
        Ok(client) => client,
        Err(err) => {
            tracing::warn!(error = %err, "LANTING_REDIS_URL is not a usable Redis URL; run events will be polled");
            return None;
        }
    };

    match client.get_multiplexed_async_connection().await {
        Ok(_) => Some(client),
        Err(err) => {
            tracing::warn!(error = %err, "could not reach Redis; run events will be polled");
            None
        }
    }
}

/// Resolves when the process receives Ctrl-C.
async fn shutdown_signal() {
    if let Err(err) = tokio::signal::ctrl_c().await {
        tracing::warn!(error = %err, "could not listen for Ctrl-C");
    }
}
