//! NSH gateway: the HTTP and SSE surface consumed by the lanting clients.
//!
//! The gateway is stateless: it authenticates the caller (M0 dev bearer token,
//! see `crates/auth`), authorizes the action (`crates/authz`), and reads or
//! writes through [`Backend`], which pins every statement to the caller's
//! tenant. Run events are never buffered here — `GET /runs/{id}/events`
//! replays them from `run_events` and then tails the log, so a restart or a
//! second replica sees exactly the same sequence (ADR 0003).
//!
//! The paths and payloads are aligned with `apps/client/src/api.ts` and
//! `apps/client/src/sse.ts`; see [`routes`] for the route table.

pub mod error;
pub mod routes;
pub mod sse;
pub mod state;

pub use error::ApiError;
pub use state::{AppState, Backend, DEFAULT_MODEL, PgBackend, RunView, SessionView};

use auth::AuthState;
use axum::Extension;
use axum::Router;
use axum::routing::{get, post};
use tower_http::cors::CorsLayer;

/// Builds the gateway router.
///
/// The route table mirrors `apps/client/src/api.ts`:
///
/// ```text
/// GET  /healthz
/// GET  /sessions
/// POST /sessions
/// POST /sessions/{id}/runs
/// POST /runs/{id}/cancel
/// GET  /runs/{id}/events?from_seq=N
/// ```
pub fn build_router(state: AppState) -> Router {
    // The `Auth` extractor reads `AuthState` from the request extensions, so
    // the extractor stays usable for any router state.
    let auth: AuthState = state.auth.clone();

    Router::new()
        .route("/healthz", get(routes::healthz))
        .route(
            "/sessions",
            get(routes::list_sessions).post(routes::create_session),
        )
        .route("/sessions/{id}/runs", post(routes::create_run))
        .route("/runs/{id}/cancel", post(routes::cancel_run))
        .route("/runs/{id}/events", get(routes::run_events))
        .layer(Extension(auth))
        // The clients are native and web builds served from another origin.
        .layer(CorsLayer::permissive())
        .with_state(state)
}

#[cfg(test)]
mod tests;
