//! `computerd` binary: the daemon that runs inside a remote computer.
//!
//! It listens on `LANTING_COMPUTERD_ADDR` (default `0.0.0.0:7777`), answers
//! `GET /healthz` and serves the terminal on `GET /terminal` as a WebSocket
//! carrying the JSON text frame protocol of `lanting_computerd::frame`.
//!
//! The gateway proxies `GET /computers/{id}/terminal` to this endpoint, so the
//! protocol is the only contract between the two processes.

use std::io::Read;
use std::process::ExitCode;
use std::sync::Arc;

use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Query, Request, State};
use axum::http::{StatusCode, header::AUTHORIZATION};
use axum::middleware::{self, Next};
use axum::response::IntoResponse;
use axum::response::Response;
use axum::routing::{get, post, put};
use axum::{Json, Router};
use futures_util::{SinkExt, StreamExt};
use lanting_computerd::browser::{BrowserError, BrowserManager, BrowserRequest, BrowserResponse};
use lanting_computerd::frame::Frame;
use lanting_computerd::ops::{
    ExecRequest, ExecResponse, FsBytes, FsContent, FsListing, FsWriteRequest, OpsError, Workspace,
};
use lanting_computerd::pty::PtySession;
use lanting_computerd::shell::select_shell;
use serde::Deserialize;
use serde_json::json;
use tokio::sync::mpsc;
use tracing_subscriber::EnvFilter;

/// Environment variable overriding the listen address.
const ENV_ADDR: &str = "LANTING_COMPUTERD_ADDR";
/// Environment variable overriding the workspace root.
const ENV_WORKSPACE: &str = "LANTING_COMPUTERD_WORKSPACE";
/// Environment variable enabling bearer-token authentication.
const ENV_TOKEN: &str = "LANTING_COMPUTERD_TOKEN";
/// Default listen address.
const DEFAULT_ADDR: &str = "0.0.0.0:7777";
/// Default terminal size of a fresh session.
const DEFAULT_COLS: u16 = 80;
/// Default terminal rows of a fresh session.
const DEFAULT_ROWS: u16 = 24;

/// Shared state of the daemon.
#[derive(Clone, Default)]
struct DaemonState {
    workspace: Option<Workspace>,
    browser: BrowserManager,
    token: Option<String>,
}

/// One event produced by the PTY reader thread.
enum PtyEvent {
    /// Bytes read from the shell.
    Data(Vec<u8>),
    /// The shell exited with this status.
    Exit(Option<i32>),
}

#[tokio::main]
async fn main() -> ExitCode {
    let filter = EnvFilter::try_new("info").unwrap_or_else(|_| EnvFilter::new("info"));
    let _ = tracing_subscriber::fmt().with_env_filter(filter).try_init();

    let addr = std::env::var(ENV_ADDR)
        .ok()
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| DEFAULT_ADDR.to_owned());
    let workspace_root = std::env::var(ENV_WORKSPACE)
        .ok()
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| {
            if std::path::Path::new("/workspace").exists() {
                "/workspace".to_owned()
            } else {
                ".".to_owned()
            }
        });
    let workspace = match Workspace::new(&workspace_root).await {
        Ok(workspace) => workspace,
        Err(err) => {
            eprintln!("computerd: could not prepare workspace {workspace_root}: {err}");
            return ExitCode::from(1);
        }
    };

    let state = DaemonState {
        workspace: Some(workspace),
        browser: BrowserManager::default(),
        token: std::env::var(ENV_TOKEN)
            .ok()
            .map(|value| value.trim().to_owned())
            .filter(|value| !value.is_empty()),
    };
    let app = app(state);

    let listener = match tokio::net::TcpListener::bind(&addr).await {
        Ok(listener) => listener,
        Err(err) => {
            eprintln!("computerd: could not bind {addr}: {err}");
            return ExitCode::from(1);
        }
    };
    tracing::info!(addr = %addr, "computerd listening");

    match axum::serve(listener, app)
        .with_graceful_shutdown(shutdown_signal())
        .await
    {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("computerd: {err}");
            ExitCode::from(1)
        }
    }
}

fn app(state: DaemonState) -> Router {
    Router::new()
        .route("/healthz", get(healthz))
        .route("/terminal", get(terminal))
        .route("/exec", post(exec))
        .route("/fs", get(fs_list))
        .route("/fs/read", get(fs_read))
        .route("/fs/read-bytes", get(fs_read_bytes))
        .route("/fs/write", put(fs_write))
        .route("/browser", post(browser))
        .layer(middleware::from_fn_with_state(
            state.clone(),
            require_computer_token,
        ))
        .with_state(state)
}

async fn require_computer_token(
    State(state): State<DaemonState>,
    request: Request,
    next: Next,
) -> Response {
    if request.uri().path() == "/healthz" {
        return next.run(request).await;
    }
    let Some(expected) = state.token.as_deref() else {
        return next.run(request).await;
    };
    let bearer = request
        .headers()
        .get(AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.strip_prefix("Bearer "));
    let direct = request
        .headers()
        .get("x-lanting-computer-token")
        .and_then(|value| value.to_str().ok());
    if bearer == Some(expected) || direct == Some(expected) {
        return next.run(request).await;
    }
    (
        StatusCode::UNAUTHORIZED,
        Json(json!({
            "code": "unauthorized",
            "message": "invalid or missing computer token"
        })),
    )
        .into_response()
}

/// `GET /healthz` — liveness probe.
async fn healthz(State(_state): State<DaemonState>) -> impl IntoResponse {
    Json(json!({ "status": "ok" }))
}

fn workspace(state: &DaemonState) -> Result<&Workspace, OpsError> {
    state
        .workspace
        .as_ref()
        .ok_or_else(|| OpsError::Io(std::io::Error::other("workspace is unavailable")))
}

/// `POST /exec` — runs a shell command inside the workspace.
async fn exec(
    State(state): State<DaemonState>,
    Json(request): Json<ExecRequest>,
) -> Result<Json<ExecResponse>, OpsError> {
    Ok(Json(workspace(&state)?.exec(request).await?))
}

/// Query string of the file endpoints.
#[derive(Debug, Default, Deserialize)]
struct PathQuery {
    #[serde(default)]
    path: String,
}

/// `GET /fs` — lists one workspace directory.
async fn fs_list(
    State(state): State<DaemonState>,
    Query(query): Query<PathQuery>,
) -> Result<Json<FsListing>, OpsError> {
    Ok(Json(workspace(&state)?.list(&query.path).await?))
}

/// `GET /fs/read` — reads a workspace file.
async fn fs_read(
    State(state): State<DaemonState>,
    Query(query): Query<PathQuery>,
) -> Result<Json<FsContent>, OpsError> {
    Ok(Json(workspace(&state)?.read(&query.path).await?))
}

/// `GET /fs/read-bytes` — reads a workspace file as Base64.
async fn fs_read_bytes(
    State(state): State<DaemonState>,
    Query(query): Query<PathQuery>,
) -> Result<Json<FsBytes>, OpsError> {
    Ok(Json(workspace(&state)?.read_bytes(&query.path).await?))
}

/// `PUT /fs/write` — writes a workspace file.
async fn fs_write(
    State(state): State<DaemonState>,
    Json(request): Json<FsWriteRequest>,
) -> Result<StatusCode, OpsError> {
    workspace(&state)?.write(request).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `POST /browser` — executes one headless Chromium action over CDP.
async fn browser(
    State(state): State<DaemonState>,
    Json(request): Json<BrowserRequest>,
) -> Result<Json<BrowserResponse>, BrowserError> {
    Ok(Json(state.browser.execute(request).await?))
}

/// `GET /terminal` — upgrades to a WebSocket carrying the PTY frame protocol.
async fn terminal(State(_state): State<DaemonState>, ws: WebSocketUpgrade) -> impl IntoResponse {
    ws.on_upgrade(handle_terminal)
}

/// Runs one terminal session until the client disconnects or the shell exits.
async fn handle_terminal(socket: WebSocket) {
    let shell = select_shell();

    let session = match PtySession::spawn(&shell, DEFAULT_COLS, DEFAULT_ROWS) {
        Ok(session) => session,
        Err(err) => {
            tracing::warn!(shell = %shell, error = %err, "could not start the shell");
            let (mut sink, _stream) = socket.split();
            let frame = Frame::Exit { code: Some(1) };
            let _ = sink.send(Message::Text(frame.encode().into())).await;
            let _ = sink.send(Message::Close(None)).await;
            return;
        }
    };

    let mut reader = match session.take_reader() {
        Ok(reader) => reader,
        Err(err) => {
            tracing::warn!(error = %err, "could not take the pty reader");
            let _ = session.kill();
            return;
        }
    };
    let session = Arc::new(session);

    let (event_tx, mut event_rx) = mpsc::channel::<PtyEvent>(64);
    {
        let session = Arc::clone(&session);
        std::thread::spawn(move || {
            let mut buffer = [0u8; 4096];
            loop {
                match reader.read(&mut buffer) {
                    Ok(0) | Err(_) => break,
                    Ok(read) => {
                        if event_tx
                            .blocking_send(PtyEvent::Data(buffer[..read].to_vec()))
                            .is_err()
                        {
                            break;
                        }
                    }
                }
            }
            let code = session.wait().ok().flatten();
            let _ = event_tx.blocking_send(PtyEvent::Exit(code));
        });
    }

    let (mut sink, mut stream) = socket.split();

    loop {
        tokio::select! {
            incoming = stream.next() => {
                match incoming {
                    Some(Ok(Message::Text(text))) => {
                        match Frame::decode(text.as_str()) {
                            Ok(Frame::Stdin { data }) => {
                                match Frame::decode_data(&data) {
                                    Ok(bytes) => {
                                        if session.write(&bytes).is_err() {
                                            break;
                                        }
                                    }
                                    Err(err) => {
                                        tracing::warn!(error = %err, "invalid stdin payload");
                                        break;
                                    }
                                }
                            }
                            Ok(Frame::Resize { cols, rows }) => {
                                if session.resize(cols, rows).is_err() {
                                    break;
                                }
                            }
                            Ok(Frame::Exit { .. }) => {
                                let _ = session.kill();
                                break;
                            }
                            // The daemon never expects stdout frames from the client.
                            Ok(Frame::Stdout { .. }) => {}
                            Err(err) => {
                                tracing::warn!(error = %err, "invalid frame from the client");
                                break;
                            }
                        }
                    }
                    Some(Ok(Message::Close(_))) | None => {
                        let _ = session.kill();
                        break;
                    }
                    Some(Ok(Message::Ping(_)))
                    | Some(Ok(Message::Pong(_)))
                    | Some(Ok(Message::Binary(_))) => {}
                    Some(Err(_)) => {
                        let _ = session.kill();
                        break;
                    }
                }
            }
            event = event_rx.recv() => {
                match event {
                    Some(PtyEvent::Data(bytes)) => {
                        let frame = Frame::Stdout {
                            data: Frame::encode_data(&bytes),
                        };
                        if sink.send(Message::Text(frame.encode().into())).await.is_err() {
                            let _ = session.kill();
                            break;
                        }
                    }
                    Some(PtyEvent::Exit(code)) => {
                        let frame = Frame::Exit { code };
                        let _ = sink.send(Message::Text(frame.encode().into())).await;
                        let _ = sink.send(Message::Close(None)).await;
                        break;
                    }
                    None => break,
                }
            }
        }
    }

    let _ = session.kill();
}

/// Resolves when the process receives Ctrl-C.
async fn shutdown_signal() {
    if let Err(err) = tokio::signal::ctrl_c().await {
        tracing::warn!(error = %err, "could not listen for Ctrl-C");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    async fn spawn_daemon(token: Option<&str>) -> (String, TempDir) {
        let dir = tempfile::tempdir().expect("temp workspace");
        let workspace = Workspace::new(dir.path()).await.expect("workspace");
        let state = DaemonState {
            workspace: Some(workspace),
            browser: BrowserManager::default(),
            token: token.map(str::to_owned),
        };
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind ephemeral port");
        let addr = listener.local_addr().expect("listener address");
        tokio::spawn(async move {
            let _ = axum::serve(listener, app(state)).await;
        });
        (format!("http://{addr}"), dir)
    }

    #[tokio::test]
    async fn healthz_is_public_but_exec_requires_the_bearer_token() {
        let (base, _dir) = spawn_daemon(Some("secret-token")).await;
        let client = reqwest::Client::new();

        let health = client
            .get(format!("{base}/healthz"))
            .send()
            .await
            .expect("healthz response");
        assert_eq!(health.status(), reqwest::StatusCode::OK);

        let denied = client
            .post(format!("{base}/exec"))
            .json(&json!({ "command": "printf denied" }))
            .send()
            .await
            .expect("unauthenticated exec response");
        assert_eq!(denied.status(), reqwest::StatusCode::UNAUTHORIZED);

        let wrong = client
            .post(format!("{base}/exec"))
            .bearer_auth("wrong-token")
            .json(&json!({ "command": "printf wrong" }))
            .send()
            .await
            .expect("wrong-token exec response");
        assert_eq!(wrong.status(), reqwest::StatusCode::UNAUTHORIZED);

        let allowed = client
            .post(format!("{base}/exec"))
            .bearer_auth("secret-token")
            .json(&json!({ "command": "printf allowed" }))
            .send()
            .await
            .expect("authenticated exec response");
        assert_eq!(allowed.status(), reqwest::StatusCode::OK);
        let body: ExecResponse = allowed.json().await.expect("exec payload");
        assert_eq!(body.exit_code, Some(0));
        assert_eq!(body.stdout, "allowed");
    }

    #[tokio::test]
    async fn direct_computer_token_header_is_accepted() {
        let (base, _dir) = spawn_daemon(Some("secret-token")).await;
        let response = reqwest::Client::new()
            .post(format!("{base}/exec"))
            .header("x-lanting-computer-token", "secret-token")
            .json(&json!({ "command": "printf direct" }))
            .send()
            .await
            .expect("direct-header exec response");
        assert_eq!(response.status(), reqwest::StatusCode::OK);
        let body: ExecResponse = response.json().await.expect("exec payload");
        assert_eq!(body.stdout, "direct");
    }
}
