//! Headless Chromium automation over the Chrome DevTools Protocol.
//!
//! `computerd` starts Chromium lazily on the first `/browser` request and
//! keeps one page target alive across calls, so an agent can open a page,
//! inspect its interactive elements, click/type and take screenshots.

use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use axum::Json;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use futures_util::{SinkExt, StreamExt};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use thiserror::Error;
use tokio::process::{Child, Command};
use tokio::sync::Mutex;
use tokio_tungstenite::tungstenite::Message;

const DEFAULT_CHROMIUM_BIN: &str = "chromium";
const DEFAULT_DEBUG_PORT: u16 = 9222;
const MAX_TEXT_CHARS: usize = 12_000;
const MAX_ELEMENTS: usize = 80;

const SNAPSHOT_JS: &str = r#"(() => {
  document.querySelectorAll("[data-lanting-ref]").forEach((el) => el.removeAttribute("data-lanting-ref"));
  const selector = 'a,button,input,textarea,select,[role="button"],[role="link"],[contenteditable="true"]';
  const elements = [];
  let next = 0;
  for (const el of document.querySelectorAll(selector)) {
    const rect = el.getBoundingClientRect();
    if (rect.width <= 0 || rect.height <= 0) continue;
    const ref = String(++next);
    el.setAttribute("data-lanting-ref", ref);
    elements.push({
      ref,
      tag: el.tagName.toLowerCase(),
      input_type: el.getAttribute("type") || undefined,
      role: el.getAttribute("role") || undefined,
      text: String(el.innerText || el.value || el.getAttribute("aria-label") || el.getAttribute("placeholder") || "").trim().slice(0, 200),
      href: el.href || undefined,
      placeholder: el.getAttribute("placeholder") || undefined,
      value: (typeof el.value === "string") ? el.value.slice(0, 200) : undefined,
    });
    if (elements.length >= 80) break;
  }
  return {
    url: location.href,
    title: document.title,
    text: String(document.body ? document.body.innerText : "").slice(0, 12000),
    elements,
  };
})()"#;

/// Request sent to `POST /browser`.
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub struct BrowserRequest {
    /// `open`, `snapshot`, `click`, `type`, `key`, `scroll`, `back`, `forward`
    /// or `screenshot`.
    pub action: String,
    /// URL for `open`.
    #[serde(default)]
    pub url: Option<String>,
    /// Element ref from the latest snapshot.
    #[serde(default, rename = "ref", alias = "target_ref")]
    pub target_ref: Option<String>,
    /// CSS selector alternative to `ref`.
    #[serde(default)]
    pub selector: Option<String>,
    /// Text for `type`.
    #[serde(default)]
    pub text: Option<String>,
    /// Key for `key` (`Enter`, `Tab`, `Escape`, `Backspace`, `ArrowDown`, ...).
    #[serde(default)]
    pub key: Option<String>,
    /// Pixels for `scroll` (positive scrolls down).
    #[serde(default)]
    pub amount: Option<i32>,
    /// Capture the full page for `screenshot`.
    #[serde(default)]
    pub full_page: Option<bool>,
}

/// One interactive element in a page snapshot.
#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
pub struct BrowserElement {
    /// Stable ref valid until the next snapshot.
    #[serde(rename = "ref")]
    pub ref_id: String,
    /// Lower-case tag name.
    pub tag: String,
    /// Input type, when applicable.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input_type: Option<String>,
    /// ARIA role, when present.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<String>,
    /// Visible label/text.
    pub text: String,
    /// Link target.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub href: Option<String>,
    /// Input placeholder.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub placeholder: Option<String>,
    /// Current input value.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<String>,
}

/// Response of `POST /browser`.
#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
pub struct BrowserResponse {
    /// Executed action.
    pub action: String,
    /// Current page URL.
    pub url: String,
    /// Current page title.
    pub title: String,
    /// Visible page text, truncated.
    pub text: String,
    /// Interactive elements with refs.
    #[serde(default)]
    pub elements: Vec<BrowserElement>,
    /// PNG screenshot as base64 for `screenshot`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub screenshot_png_base64: Option<String>,
}

/// Browser automation failure.
#[derive(Clone, Debug, Error, PartialEq, Eq)]
pub enum BrowserError {
    /// Invalid action or arguments.
    #[error("invalid browser request: {0}")]
    InvalidRequest(String),
    /// Chromium could not be started or connected.
    #[error("browser unavailable: {0}")]
    Unavailable(String),
    /// CDP returned an error or closed the connection.
    #[error("browser protocol error: {0}")]
    Protocol(String),
    /// A browser operation exceeded its deadline.
    #[error("browser operation timed out")]
    Timeout,
}

impl IntoResponse for BrowserError {
    fn into_response(self) -> Response {
        let status = match self {
            Self::InvalidRequest(_) => StatusCode::BAD_REQUEST,
            Self::Unavailable(_) => StatusCode::SERVICE_UNAVAILABLE,
            Self::Protocol(_) => StatusCode::BAD_GATEWAY,
            Self::Timeout => StatusCode::GATEWAY_TIMEOUT,
        };
        let code = match self {
            Self::InvalidRequest(_) => "invalid_browser_request",
            Self::Unavailable(_) => "browser_unavailable",
            Self::Protocol(_) => "browser_protocol_error",
            Self::Timeout => "browser_timeout",
        };
        (
            status,
            Json(json!({ "code": code, "message": self.to_string() })),
        )
            .into_response()
    }
}

/// Lazy, serialized Chromium session owned by one `computerd` process.
#[derive(Clone, Default)]
pub struct BrowserManager {
    session: Arc<Mutex<Option<BrowserSession>>>,
    launch: Option<BrowserLaunch>,
}

/// Optional launcher prefix used when Chromium itself must run under an OS
/// sandbox. `args` are placed before Chromium's CDP arguments and normally
/// include the Chromium executable at their end.
#[derive(Clone, Debug)]
pub struct BrowserLaunch {
    pub program: String,
    pub args: Vec<String>,
    pub port: u16,
    pub user_data_dir: String,
}

impl BrowserManager {
    /// Builds a manager whose Chromium process starts through `launch`.
    pub fn with_launch(launch: BrowserLaunch) -> Self {
        Self {
            session: Arc::new(Mutex::new(None)),
            launch: Some(launch),
        }
    }

    /// Executes one browser action, starting Chromium on first use.
    pub async fn execute(&self, request: BrowserRequest) -> Result<BrowserResponse, BrowserError> {
        let mut guard = self.session.lock().await;
        if let Some(session) = guard.as_mut()
            && !session.alive().await
        {
            *guard = None;
        }
        if guard.is_none() {
            *guard = Some(BrowserSession::start(self.launch.as_ref()).await?);
        }
        let session = guard.as_mut().expect("browser session was just started");
        match session.execute(&request).await {
            Ok(response) => Ok(response),
            Err(err @ (BrowserError::Unavailable(_) | BrowserError::Protocol(_))) => {
                *guard = None;
                Err(err)
            }
            Err(err) => Err(err),
        }
    }
}

struct BrowserSession {
    child: Child,
    socket: tokio_tungstenite::WebSocketStream<
        tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>,
    >,
    next_id: u64,
    session_id: String,
}

impl BrowserSession {
    async fn start(launch: Option<&BrowserLaunch>) -> Result<Self, BrowserError> {
        let binary = std::env::var("LANTING_CHROMIUM_BIN")
            .ok()
            .filter(|value| !value.trim().is_empty())
            .unwrap_or_else(|| DEFAULT_CHROMIUM_BIN.to_owned());
        let port = launch.map(|launch| launch.port).unwrap_or_else(|| {
            std::env::var("LANTING_CHROMIUM_PORT")
                .ok()
                .and_then(|value| value.parse::<u16>().ok())
                .unwrap_or(DEFAULT_DEBUG_PORT)
        });
        let user_data = launch
            .map(|launch| launch.user_data_dir.clone())
            .unwrap_or_else(|| format!("/tmp/lanting-chrome-{port}"));
        let mut args = vec![
            "--headless=new".to_owned(),
            "--disable-gpu".to_owned(),
            "--no-sandbox".to_owned(),
            "--disable-dev-shm-usage".to_owned(),
            "--no-first-run".to_owned(),
            "--no-default-browser-check".to_owned(),
            "--disable-extensions".to_owned(),
            "--disable-background-networking".to_owned(),
            "--remote-allow-origins=*".to_owned(),
            "--window-size=1280,800".to_owned(),
            format!("--remote-debugging-port={port}"),
            format!("--user-data-dir={user_data}"),
        ];
        if let Ok(proxy) = std::env::var("HTTPS_PROXY").or_else(|_| std::env::var("HTTP_PROXY"))
            && !proxy.trim().is_empty()
        {
            args.push(format!("--proxy-server={}", proxy.trim()));
        }
        let (program, prefix) = launch
            .map(|launch| (launch.program.as_str(), launch.args.as_slice()))
            .unwrap_or((binary.as_str(), &[]));
        let mut child = Command::new(program)
            .args(prefix)
            .args(&args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .map_err(|err| BrowserError::Unavailable(format!("could not start {binary}: {err}")))?;
        let version_url = format!("http://127.0.0.1:{port}/json/version");
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(1))
            .no_proxy()
            .build()
            .map_err(|err| BrowserError::Unavailable(err.to_string()))?;
        let mut websocket_url = None;
        for _ in 0..60 {
            if let Ok(Some(status)) = child.try_wait() {
                return Err(BrowserError::Unavailable(format!(
                    "chromium exited before CDP was ready ({status})"
                )));
            }
            if let Ok(response) = client.get(&version_url).send().await
                && let Ok(value) = response.json::<Value>().await
                && let Some(url) = value.get("webSocketDebuggerUrl").and_then(Value::as_str)
            {
                websocket_url = Some(url.to_owned());
                break;
            }
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
        let websocket_url = websocket_url.ok_or_else(|| {
            BrowserError::Unavailable("chromium did not expose a CDP websocket".to_owned())
        })?;
        let (socket, _) = tokio_tungstenite::connect_async(&websocket_url)
            .await
            .map_err(|err| BrowserError::Unavailable(err.to_string()))?;
        let mut session = Self {
            child,
            socket,
            next_id: 0,
            session_id: String::new(),
        };
        let target = session
            .send_raw("Target.createTarget", json!({"url": "about:blank"}), None)
            .await?;
        let target_id = target
            .get("targetId")
            .and_then(Value::as_str)
            .ok_or_else(|| BrowserError::Protocol("createTarget returned no targetId".to_owned()))?
            .to_owned();
        let attached = session
            .send_raw(
                "Target.attachToTarget",
                json!({"targetId": target_id, "flatten": true}),
                None,
            )
            .await?;
        session.session_id = attached
            .get("sessionId")
            .and_then(Value::as_str)
            .ok_or_else(|| {
                BrowserError::Protocol("attachToTarget returned no sessionId".to_owned())
            })?
            .to_owned();
        session.send("Page.enable", json!({})).await?;
        session.send("Runtime.enable", json!({})).await?;
        Ok(session)
    }

    async fn alive(&mut self) -> bool {
        matches!(self.child.try_wait(), Ok(None))
    }

    async fn send(&mut self, method: &str, params: Value) -> Result<Value, BrowserError> {
        let session = self.session_id.clone();
        self.send_raw(method, params, Some(&session)).await
    }

    async fn send_raw(
        &mut self,
        method: &str,
        params: Value,
        session_id: Option<&str>,
    ) -> Result<Value, BrowserError> {
        self.next_id += 1;
        let id = self.next_id;
        let mut payload = json!({"id": id, "method": method, "params": params});
        if let Some(session_id) = session_id {
            payload["sessionId"] = json!(session_id);
        }
        self.socket
            .send(Message::Text(payload.to_string().into()))
            .await
            .map_err(|err| BrowserError::Protocol(err.to_string()))?;
        loop {
            let incoming = tokio::time::timeout(Duration::from_secs(30), self.socket.next())
                .await
                .map_err(|_| BrowserError::Timeout)?
                .ok_or_else(|| BrowserError::Protocol("CDP websocket closed".to_owned()))?
                .map_err(|err| BrowserError::Protocol(err.to_string()))?;
            let Message::Text(text) = incoming else {
                continue;
            };
            let value: Value = serde_json::from_str(text.as_str())
                .map_err(|err| BrowserError::Protocol(err.to_string()))?;
            if value.get("id").and_then(Value::as_u64) != Some(id) {
                continue;
            }
            if let Some(error) = value.get("error") {
                let message = error
                    .get("message")
                    .and_then(Value::as_str)
                    .unwrap_or("CDP command failed");
                return Err(BrowserError::Protocol(message.to_owned()));
            }
            return Ok(value.get("result").cloned().unwrap_or(Value::Null));
        }
    }

    async fn evaluate(&mut self, expression: &str) -> Result<Value, BrowserError> {
        let result = self
            .send(
                "Runtime.evaluate",
                json!({
                    "expression": expression,
                    "returnByValue": true,
                    "awaitPromise": true,
                }),
            )
            .await?;
        if let Some(exception) = result.get("exceptionDetails") {
            let message = exception
                .get("exception")
                .and_then(|value| value.get("description"))
                .and_then(Value::as_str)
                .or_else(|| exception.get("text").and_then(Value::as_str))
                .unwrap_or("JavaScript evaluation failed");
            return Err(BrowserError::Protocol(message.to_owned()));
        }
        Ok(result
            .get("result")
            .and_then(|value| value.get("value"))
            .cloned()
            .unwrap_or(Value::Null))
    }

    async fn wait_ready(&mut self) -> Result<(), BrowserError> {
        for _ in 0..60 {
            if let Ok(state) = self.evaluate("document.readyState").await
                && state.as_str() == Some("complete")
            {
                tokio::time::sleep(Duration::from_millis(250)).await;
                return Ok(());
            }
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
        Ok(())
    }

    async fn snapshot(&mut self, action: &str) -> Result<BrowserResponse, BrowserError> {
        let value = self.evaluate(SNAPSHOT_JS).await?;
        let elements = value
            .get("elements")
            .and_then(Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .take(MAX_ELEMENTS)
                    .filter_map(|item| serde_json::from_value::<BrowserElement>(item.clone()).ok())
                    .collect()
            })
            .unwrap_or_default();
        let text = value
            .get("text")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let text: String = text.chars().take(MAX_TEXT_CHARS).collect();
        Ok(BrowserResponse {
            action: action.to_owned(),
            url: value
                .get("url")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned(),
            title: value
                .get("title")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned(),
            text,
            elements,
            screenshot_png_base64: None,
        })
    }

    async fn execute(&mut self, request: &BrowserRequest) -> Result<BrowserResponse, BrowserError> {
        let action = request.action.trim().to_ascii_lowercase();
        match action.as_str() {
            "open" => {
                let url = request
                    .url
                    .as_deref()
                    .map(str::trim)
                    .filter(|value| !value.is_empty())
                    .ok_or_else(|| {
                        BrowserError::InvalidRequest("url is required for open".to_owned())
                    })?;
                if !(url.starts_with("http://")
                    || url.starts_with("https://")
                    || url == "about:blank")
                {
                    return Err(BrowserError::InvalidRequest(
                        "only http(s) URLs or about:blank may be opened".to_owned(),
                    ));
                }
                self.send("Page.navigate", json!({"url": url})).await?;
                self.wait_ready().await?;
                self.snapshot(&action).await
            }
            "snapshot" => self.snapshot(&action).await,
            "click" => {
                let target = target_expression(request)?;
                let expression = format!(
                    "(() => {{ const target = {target}; if (!target) return {{ok:false,error:'element not found'}}; target.scrollIntoView({{block:'center'}}); target.click(); return {{ok:true}}; }})()"
                );
                check_js_result(self.evaluate(&expression).await?)?;
                tokio::time::sleep(Duration::from_millis(300)).await;
                let _ = self.wait_ready().await;
                self.snapshot(&action).await
            }
            "type" => {
                let target = target_expression(request)?;
                let text = serde_json::to_string(request.text.as_deref().unwrap_or_default())
                    .map_err(|err| BrowserError::InvalidRequest(err.to_string()))?;
                let expression = format!(
                    "(() => {{ const target = {target}; if (!target) return {{ok:false,error:'element not found'}}; const text = {text}; target.focus(); if (target instanceof HTMLInputElement || target instanceof HTMLTextAreaElement || target instanceof HTMLSelectElement) {{ const proto = target instanceof HTMLSelectElement ? HTMLSelectElement.prototype : target instanceof HTMLTextAreaElement ? HTMLTextAreaElement.prototype : HTMLInputElement.prototype; const setter = Object.getOwnPropertyDescriptor(proto, 'value')?.set; if (setter) setter.call(target, text); else target.value = text; target.dispatchEvent(new Event('input', {{bubbles:true}})); target.dispatchEvent(new Event('change', {{bubbles:true}})); }} else if (target.isContentEditable) {{ target.textContent = text; target.dispatchEvent(new InputEvent('input', {{bubbles:true, data:text}})); }} else {{ return {{ok:false,error:'element is not editable'}}; }} return {{ok:true}}; }})()"
                );
                check_js_result(self.evaluate(&expression).await?)?;
                tokio::time::sleep(Duration::from_millis(250)).await;
                self.snapshot(&action).await
            }
            "key" => {
                let key = request
                    .key
                    .as_deref()
                    .map(str::trim)
                    .filter(|value| !value.is_empty())
                    .ok_or_else(|| {
                        BrowserError::InvalidRequest("key is required for key".to_owned())
                    })?;
                if key.chars().count() == 1 {
                    self.send("Input.insertText", json!({"text": key})).await?;
                } else {
                    let (code, virtual_key) = key_code(key).ok_or_else(|| {
                        BrowserError::InvalidRequest(format!("unsupported key {key}"))
                    })?;
                    let mut down = json!({
                        "type": "keyDown",
                        "key": key,
                        "code": code,
                        "windowsVirtualKeyCode": virtual_key,
                        "nativeVirtualKeyCode": virtual_key,
                    });
                    if key == "Enter" {
                        down["text"] = json!("\r");
                    }
                    self.send("Input.dispatchKeyEvent", down).await?;
                    self.send(
                        "Input.dispatchKeyEvent",
                        json!({
                            "type": "keyUp",
                            "key": key,
                            "code": code,
                            "windowsVirtualKeyCode": virtual_key,
                            "nativeVirtualKeyCode": virtual_key,
                        }),
                    )
                    .await?;
                }
                tokio::time::sleep(Duration::from_millis(300)).await;
                let _ = self.wait_ready().await;
                self.snapshot(&action).await
            }
            "scroll" => {
                let amount = request.amount.unwrap_or(600).clamp(-5000, 5000);
                self.evaluate(&format!("window.scrollBy(0, {amount}); true"))
                    .await?;
                tokio::time::sleep(Duration::from_millis(300)).await;
                self.snapshot(&action).await
            }
            "back" | "forward" => {
                let direction = if action == "back" { "back" } else { "forward" };
                self.evaluate(&format!("history.{direction}(); true"))
                    .await?;
                tokio::time::sleep(Duration::from_millis(800)).await;
                let _ = self.wait_ready().await;
                self.snapshot(&action).await
            }
            "screenshot" => {
                let capture = self
                    .send(
                        "Page.captureScreenshot",
                        json!({
                            "format": "png",
                            "fromSurface": true,
                            "captureBeyondViewport": request.full_page.unwrap_or(false),
                        }),
                    )
                    .await?;
                let data = capture
                    .get("data")
                    .and_then(Value::as_str)
                    .ok_or_else(|| {
                        BrowserError::Protocol("captureScreenshot returned no data".to_owned())
                    })?
                    .to_owned();
                let mut response = self.snapshot(&action).await?;
                response.screenshot_png_base64 = Some(data);
                Ok(response)
            }
            other => Err(BrowserError::InvalidRequest(format!(
                "unsupported browser action {other}"
            ))),
        }
    }
}

fn target_expression(request: &BrowserRequest) -> Result<String, BrowserError> {
    if let Some(reference) = request
        .target_ref
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        let reference = serde_json::to_string(reference)
            .map_err(|err| BrowserError::InvalidRequest(err.to_string()))?;
        return Ok(format!(
            "[...document.querySelectorAll('[data-lanting-ref]')].find((el) => el.getAttribute('data-lanting-ref') === {reference})"
        ));
    }
    if let Some(selector) = request
        .selector
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        let selector = serde_json::to_string(selector)
            .map_err(|err| BrowserError::InvalidRequest(err.to_string()))?;
        return Ok(format!("document.querySelector({selector})"));
    }
    Err(BrowserError::InvalidRequest(
        "ref or selector is required".to_owned(),
    ))
}

fn check_js_result(value: Value) -> Result<(), BrowserError> {
    if value.get("ok").and_then(Value::as_bool) == Some(true) {
        return Ok(());
    }
    Err(BrowserError::InvalidRequest(
        value
            .get("error")
            .and_then(Value::as_str)
            .unwrap_or("browser element action failed")
            .to_owned(),
    ))
}

fn key_code(key: &str) -> Option<(&'static str, u32)> {
    match key {
        "Enter" => Some(("Enter", 13)),
        "Tab" => Some(("Tab", 9)),
        "Escape" => Some(("Escape", 27)),
        "Backspace" => Some(("Backspace", 8)),
        "Delete" => Some(("Delete", 46)),
        "ArrowUp" => Some(("ArrowUp", 38)),
        "ArrowDown" => Some(("ArrowDown", 40)),
        "ArrowLeft" => Some(("ArrowLeft", 37)),
        "ArrowRight" => Some(("ArrowRight", 39)),
        "Home" => Some(("Home", 36)),
        "End" => Some(("End", 35)),
        "PageUp" => Some(("PageUp", 33)),
        "PageDown" => Some(("PageDown", 34)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn browser_request_accepts_ref_alias() {
        let request: BrowserRequest =
            serde_json::from_value(json!({"action": "click", "ref": "3"})).unwrap();
        assert_eq!(request.target_ref.as_deref(), Some("3"));
        let alias: BrowserRequest =
            serde_json::from_value(json!({"action": "click", "target_ref": "4"})).unwrap();
        assert_eq!(alias.target_ref.as_deref(), Some("4"));
    }

    #[test]
    fn target_expression_prefers_ref_and_escapes_selector() {
        let by_ref = BrowserRequest {
            action: "click".to_owned(),
            target_ref: Some("7".to_owned()),
            selector: Some("#ignored".to_owned()),
            ..BrowserRequest::default()
        };
        let expression = target_expression(&by_ref).unwrap();
        assert!(expression.contains("data-lanting-ref"));
        assert!(expression.contains("\"7\""));

        let by_selector = BrowserRequest {
            action: "click".to_owned(),
            selector: Some("button[data-x=\"1\"]".to_owned()),
            ..BrowserRequest::default()
        };
        let expression = target_expression(&by_selector).unwrap();
        assert!(expression.contains("document.querySelector"));
        assert!(expression.contains("\\\"1\\\""));
    }

    #[test]
    fn named_keys_map_to_dom_codes() {
        assert_eq!(key_code("Enter"), Some(("Enter", 13)));
        assert_eq!(key_code("Escape"), Some(("Escape", 27)));
        assert_eq!(key_code("Mystery"), None);
    }
}
