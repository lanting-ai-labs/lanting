//! WebSocket proxy for `GET /computers/{id}/terminal`.
//!
//! The route upgrades the client connection and then relays the JSON text
//! frames of `computerd` (`{"type":"stdin"|"stdout"|"resize"|"exit", ...}`,
//! see `crates/computerd`) in both directions. The gateway does not decode
//! the frames: it is a transport hop, so the protocol only has to be
//! understood by the client and the daemon.
//!
//! [`TerminalConnector`] is the seam to the daemon. [`WsTerminalConnector`]
//! dials `LANTING_COMPUTERD_URL` (default `ws://127.0.0.1:7777/terminal`;
//! `{computer_id}` in the URL is replaced with the computer id, which lets a
//! deployment address one daemon per computer). Tests inject a mock connector
//! that never opens a socket.

use std::sync::Arc;

use async_trait::async_trait;
use axum::extract::ws::{Message, WebSocket};
use futures_util::{SinkExt, StreamExt};
use lanting_store::ComputerId;
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::Message as WsMessage;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;

/// Environment variable holding the daemon WebSocket URL.
pub const ENV_COMPUTERD_URL: &str = "LANTING_COMPUTERD_URL";
/// Environment variable holding the optional desktop-stream WebSocket URL.
pub const ENV_STREAM_URL: &str = "LANTING_STREAM_URL";
/// Default daemon WebSocket URL.
pub const DEFAULT_COMPUTERD_URL: &str = "ws://127.0.0.1:7777/terminal";
/// Default desktop-stream WebSocket URL.
pub const DEFAULT_STREAM_URL: &str = "ws://127.0.0.1:8082/stream";
/// The `exit` frame sent when the daemon cannot be reached.
pub const UNAVAILABLE_FRAME: &str = r#"{"type":"exit","code":null}"#;

/// Why the gateway could not reach the computer daemon.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TerminalError {
    /// The connection could not be opened.
    Unavailable(String),
}

impl std::fmt::Display for TerminalError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Unavailable(message) => write!(f, "terminal backend unavailable: {message}"),
        }
    }
}

impl std::error::Error for TerminalError {}

/// A connected terminal stream: frames to the daemon and frames from it.
pub struct TerminalStream {
    /// Sends one JSON text frame to the daemon; dropping it closes the
    /// outbound half.
    pub to_remote: mpsc::Sender<String>,
    /// Receives the JSON text frames produced by the daemon.
    pub from_remote: mpsc::Receiver<String>,
}

/// Opens a terminal stream to one computer's daemon.
#[async_trait]
pub trait TerminalConnector: Send + Sync {
    /// Connects to the daemon of `computer_id`.
    async fn connect(&self, computer_id: ComputerId) -> Result<TerminalStream, TerminalError>;
}

/// [`TerminalConnector`] that dials the `computerd` WebSocket.
#[derive(Clone, Debug)]
pub struct WsTerminalConnector {
    url: String,
    token: Option<String>,
}

impl WsTerminalConnector {
    /// Uses an explicit URL template.
    pub fn new(url: impl Into<String>) -> Self {
        Self {
            url: url.into(),
            token: None,
        }
    }

    /// Attaches a bearer token sent when opening the WebSocket.
    pub fn with_token(mut self, token: impl Into<String>) -> Self {
        let token = token.into();
        let token = token.trim();
        self.token = (!token.is_empty()).then(|| token.to_owned());
        self
    }

    /// Reads `LANTING_COMPUTERD_URL`, falling back to
    /// [`DEFAULT_COMPUTERD_URL`].
    pub fn from_env() -> Self {
        let connector = Self::from_env_or(ENV_COMPUTERD_URL, DEFAULT_COMPUTERD_URL);
        match std::env::var("LANTING_COMPUTERD_TOKEN") {
            Ok(token) => connector.with_token(token),
            Err(_) => connector,
        }
    }

    /// Reads an arbitrary stream URL environment variable.
    pub fn from_env_or(env_key: &str, default: &str) -> Self {
        let url = std::env::var(env_key)
            .ok()
            .map(|value| value.trim().to_owned())
            .filter(|value| !value.is_empty())
            .unwrap_or_else(|| default.to_owned());
        Self::new(url)
    }

    /// The URL of one computer, substituting `{computer_id}` when present.
    pub fn url_for(&self, computer_id: ComputerId) -> String {
        self.url.replace("{computer_id}", &computer_id.to_string())
    }

    fn request_for(
        &self,
        computer_id: ComputerId,
    ) -> Result<tokio_tungstenite::tungstenite::http::Request<()>, TerminalError> {
        let url = self.url_for(computer_id);
        let mut request = url
            .as_str()
            .into_client_request()
            .map_err(|err| TerminalError::Unavailable(err.to_string()))?;
        if let Some(token) = self.token.as_deref() {
            let value = reqwest::header::HeaderValue::from_str(&format!("Bearer {token}"))
                .map_err(|err| TerminalError::Unavailable(err.to_string()))?;
            request.headers_mut().insert("authorization", value);
        }
        Ok(request)
    }
}

#[async_trait]
impl TerminalConnector for WsTerminalConnector {
    async fn connect(&self, computer_id: ComputerId) -> Result<TerminalStream, TerminalError> {
        let request = self.request_for(computer_id)?;
        let (socket, _response) = tokio_tungstenite::connect_async(request)
            .await
            .map_err(|err| TerminalError::Unavailable(err.to_string()))?;

        let (mut sink, mut stream) = socket.split();
        let (to_remote, mut outbound) = mpsc::channel::<String>(64);
        let (inbound, from_remote) = mpsc::channel::<String>(64);

        // daemon -> gateway: forward every text frame.
        tokio::spawn(async move {
            while let Some(message) = stream.next().await {
                match message {
                    Ok(WsMessage::Text(text)) => {
                        if inbound.send(text.to_string()).await.is_err() {
                            break;
                        }
                    }
                    Ok(WsMessage::Close(_)) | Err(_) => break,
                    Ok(_) => {}
                }
            }
        });

        // gateway -> daemon: forward every text frame.
        tokio::spawn(async move {
            while let Some(text) = outbound.recv().await {
                if sink.send(WsMessage::Text(text.into())).await.is_err() {
                    break;
                }
            }
            let _ = sink.close().await;
        });

        Ok(TerminalStream {
            to_remote,
            from_remote,
        })
    }
}

/// Pumps frames between an upgraded client WebSocket and the computer daemon.
pub async fn proxy(
    socket: WebSocket,
    connector: Arc<dyn TerminalConnector>,
    computer_id: ComputerId,
) {
    let TerminalStream {
        to_remote,
        mut from_remote,
    } = match connector.connect(computer_id).await {
        Ok(stream) => stream,
        Err(err) => {
            tracing::warn!(computer_id = %computer_id, error = %err, "could not reach the computer daemon");
            let (mut sink, _stream) = socket.split();
            let _ = sink.send(Message::Text(UNAVAILABLE_FRAME.into())).await;
            let _ = sink.send(Message::Close(None)).await;
            return;
        }
    };

    let (mut sink, mut stream) = socket.split();

    loop {
        tokio::select! {
            incoming = stream.next() => {
                match incoming {
                    Some(Ok(Message::Text(text))) => {
                        if to_remote.send(text.to_string()).await.is_err() {
                            break;
                        }
                    }
                    Some(Ok(Message::Close(_))) | None => break,
                    Some(Ok(Message::Ping(_)))
                    | Some(Ok(Message::Pong(_)))
                    | Some(Ok(Message::Binary(_))) => {}
                    Some(Err(_)) => break,
                }
            }
            outgoing = from_remote.recv() => {
                match outgoing {
                    Some(text) => {
                        if sink.send(Message::Text(text.into())).await.is_err() {
                            break;
                        }
                    }
                    None => break,
                }
            }
        }
    }

    let _ = sink.send(Message::Close(None)).await;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_url_template_substitutes_the_computer_id() {
        let connector = WsTerminalConnector::new(
            "ws://computerd.example:7777/computers/{computer_id}/terminal",
        );
        let id = ComputerId::new(uuid::Uuid::from_u128(0x1234));
        assert_eq!(
            connector.url_for(id),
            format!("ws://computerd.example:7777/computers/{id}/terminal")
        );

        let fixed = WsTerminalConnector::new(DEFAULT_COMPUTERD_URL);
        assert_eq!(fixed.url_for(id), DEFAULT_COMPUTERD_URL);
    }

    #[test]
    fn the_connector_attaches_an_optional_bearer_token() {
        let id = ComputerId::new(uuid::Uuid::from_u128(0x1234));
        let connector =
            WsTerminalConnector::new(DEFAULT_COMPUTERD_URL).with_token("  secret-token  ");
        let request = connector.request_for(id).expect("signed request");
        assert_eq!(
            request
                .headers()
                .get("authorization")
                .and_then(|value| value.to_str().ok()),
            Some("Bearer secret-token")
        );

        let anonymous = WsTerminalConnector::new(DEFAULT_COMPUTERD_URL);
        let request = anonymous.request_for(id).expect("anonymous request");
        assert!(request.headers().get("authorization").is_none());
    }
}
