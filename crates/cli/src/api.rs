use std::time::Duration;

use anyhow::{Context, Result, anyhow};
use futures_util::StreamExt;
use reqwest::{Client, Method, Response, StatusCode};
use serde_json::{Map, Value, json};

#[derive(Clone)]
pub struct Api {
    client: Client,
    base: String,
    token: Option<String>,
    space: Option<String>,
}

#[derive(Clone, Debug, Default)]
pub struct SseEvent {
    pub id: Option<String>,
    pub event: String,
    pub data: String,
}

#[derive(Clone, Debug, Default)]
pub struct RunEvent {
    pub kind: String,
    pub value: Value,
}

impl RunEvent {
    pub fn text(&self) -> Option<&str> {
        self.value.get("text").and_then(Value::as_str)
    }

    pub fn string(&self, key: &str) -> Option<&str> {
        self.value.get(key).and_then(Value::as_str)
    }

    pub fn bool(&self, key: &str) -> Option<bool> {
        self.value.get(key).and_then(Value::as_bool)
    }
}

impl Api {
    pub fn new(base: impl Into<String>, token: Option<String>, space: Option<String>) -> Self {
        let client = Client::builder()
            .connect_timeout(Duration::from_secs(10))
            .timeout(Duration::from_secs(300))
            .build()
            .unwrap_or_else(|_| Client::new());
        Self {
            client,
            base: base.into().trim_end_matches('/').to_owned(),
            token,
            space,
        }
    }

    pub fn base(&self) -> &str {
        &self.base
    }

    pub fn token(&self) -> Option<&str> {
        self.token.as_deref()
    }

    fn request_builder(&self, method: Method, path: &str) -> reqwest::RequestBuilder {
        let url = format!("{}{}", self.base, path);
        let mut builder = self.client.request(method, url);
        if let Some(token) = &self.token {
            builder = builder.bearer_auth(token);
        }
        if let Some(space) = &self.space {
            builder = builder.header("X-Lanting-Space", space);
        }
        builder
    }

    pub async fn request(
        &self,
        method: Method,
        path: &str,
        query: &[(&str, String)],
        body: Option<Value>,
    ) -> Result<Value> {
        let mut builder = self
            .request_builder(method, path)
            .header("Accept", "application/json")
            .query(query);
        if let Some(body) = body {
            builder = builder.json(&body);
        }
        let response = builder
            .send()
            .await
            .with_context(|| format!("request {} failed", path))?;
        let response = ensure_success(response).await?;
        if response.status() == StatusCode::NO_CONTENT {
            return Ok(Value::Null);
        }
        let text = response.text().await?;
        if text.trim().is_empty() {
            return Ok(Value::Null);
        }
        serde_json::from_str(&text).with_context(|| format!("invalid JSON response from {path}"))
    }

    pub async fn request_text(
        &self,
        method: Method,
        path: &str,
        query: &[(&str, String)],
        body: Option<Value>,
    ) -> Result<String> {
        let mut builder = self
            .request_builder(method, path)
            .header("Accept", "text/plain, application/json")
            .query(query);
        if let Some(body) = body {
            builder = builder.json(&body);
        }
        let response = ensure_success(builder.send().await?).await?;
        Ok(response.text().await?)
    }

    pub async fn request_bytes(
        &self,
        method: Method,
        path: &str,
        query: &[(&str, String)],
    ) -> Result<Vec<u8>> {
        let response = ensure_success(
            self.request_builder(method, path)
                .query(query)
                .send()
                .await?,
        )
        .await?;
        Ok(response.bytes().await?.to_vec())
    }

    pub async fn upload_bytes(
        &self,
        path: &str,
        query: &[(&str, String)],
        mime: &str,
        bytes: Vec<u8>,
    ) -> Result<Value> {
        let response = ensure_success(
            self.request_builder(Method::POST, path)
                .query(query)
                .header("Accept", "application/json")
                .header("Content-Type", mime)
                .body(bytes)
                .send()
                .await?,
        )
        .await?;
        let text = response.text().await?;
        if text.trim().is_empty() {
            return Ok(Value::Null);
        }
        Ok(serde_json::from_str(&text)?)
    }

    pub async fn get(&self, path: &str, query: &[(&str, String)]) -> Result<Value> {
        self.request(Method::GET, path, query, None).await
    }

    pub async fn get_text(&self, path: &str, query: &[(&str, String)]) -> Result<String> {
        self.request_text(Method::GET, path, query, None).await
    }

    pub async fn post(&self, path: &str, body: Value) -> Result<Value> {
        self.request(Method::POST, path, &[], Some(body)).await
    }

    pub async fn post_empty(&self, path: &str) -> Result<Value> {
        self.request(Method::POST, path, &[], Some(json!({}))).await
    }

    pub async fn put(&self, path: &str, body: Value) -> Result<Value> {
        self.request(Method::PUT, path, &[], Some(body)).await
    }

    pub async fn patch(&self, path: &str, body: Value) -> Result<Value> {
        self.request(Method::PATCH, path, &[], Some(body)).await
    }

    pub async fn delete(&self, path: &str) -> Result<Value> {
        self.request(Method::DELETE, path, &[], None).await
    }

    pub async fn public_post(&self, path: &str, body: Value) -> Result<Value> {
        let url = format!("{}{}", self.base, path);
        let response = ensure_success(
            self.client
                .post(url)
                .header("Accept", "application/json")
                .json(&body)
                .send()
                .await?,
        )
        .await?;
        Ok(response.json().await?)
    }

    pub async fn public_get(&self, path: &str) -> Result<Value> {
        let url = format!("{}{}", self.base, path);
        let response = ensure_success(self.client.get(url).send().await?).await?;
        Ok(response.json().await?)
    }

    pub async fn stream_events<F>(
        &self,
        path: &str,
        query: &[(&str, String)],
        mut on_event: F,
    ) -> Result<()>
    where
        F: FnMut(SseEvent) -> Result<()>,
    {
        let builder = self
            .request_builder(Method::GET, path)
            .header("Accept", "text/event-stream")
            .query(query);
        let response = ensure_success(builder.send().await?).await?;
        let mut stream = response.bytes_stream();
        let mut buffer: Vec<u8> = Vec::new();
        while let Some(chunk) = stream.next().await {
            let chunk = chunk.context("read SSE stream")?;
            buffer.extend_from_slice(&chunk);
            while let Some(frame) = take_sse_frame(&mut buffer) {
                if let Some(event) = parse_sse_frame(&frame) {
                    on_event(event)?;
                }
            }
        }
        if !buffer.is_empty()
            && let Some(event) = parse_sse_frame(&buffer)
        {
            on_event(event)?;
        }
        Ok(())
    }
}

async fn ensure_success(response: Response) -> Result<Response> {
    if response.status().is_success() {
        return Ok(response);
    }
    let status = response.status();
    let text = response.text().await.unwrap_or_default();
    let (code, message) = match serde_json::from_str::<Value>(&text) {
        Ok(value) => (
            value
                .get("code")
                .and_then(Value::as_str)
                .unwrap_or("error")
                .to_owned(),
            value
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or(text.as_str())
                .to_owned(),
        ),
        Err(_) => ("error".to_owned(), text),
    };
    Err(anyhow!("HTTP {} {}: {}", status.as_u16(), code, message))
}

fn take_sse_frame(buffer: &mut Vec<u8>) -> Option<Vec<u8>> {
    let lf = buffer.windows(2).position(|window| window == b"\n\n");
    let crlf = buffer.windows(4).position(|window| window == b"\r\n\r\n");
    let (position, delimiter) = match (lf, crlf) {
        (Some(a), Some(b)) if a <= b => (a, 2),
        (Some(_), Some(b)) => (b, 4),
        (Some(a), None) => (a, 2),
        (None, Some(b)) => (b, 4),
        (None, None) => return None,
    };
    let frame = buffer[..position].to_vec();
    buffer.drain(..position + delimiter);
    Some(frame)
}

fn parse_sse_frame(frame: &[u8]) -> Option<SseEvent> {
    let text = String::from_utf8_lossy(frame);
    let mut event = String::new();
    let mut id = None;
    let mut data = Vec::new();
    for line in text.lines() {
        let line = line.trim_end_matches('\r');
        if line.is_empty() || line.starts_with(':') {
            continue;
        }
        let (field, value) = match line.split_once(':') {
            Some((field, value)) => (field, value.strip_prefix(' ').unwrap_or(value)),
            None => (line, ""),
        };
        match field {
            "event" => event = value.to_owned(),
            "id" => id = Some(value.to_owned()),
            "data" => data.push(value),
            _ => {}
        }
    }
    if data.is_empty() {
        return None;
    }
    Some(SseEvent {
        id,
        event: if event.is_empty() {
            "message".to_owned()
        } else {
            event
        },
        data: data.join("\n"),
    })
}

pub fn normalize_run_event(raw: &SseEvent) -> RunEvent {
    let parsed = serde_json::from_str::<Value>(&raw.data).ok();
    let Some(parsed) = parsed else {
        return RunEvent {
            kind: if raw.event.is_empty() || raw.event == "message" {
                "message".to_owned()
            } else {
                raw.event.clone()
            },
            value: json!({"text": raw.data}),
        };
    };
    let kind_value = parsed
        .get("kind")
        .filter(|value| value.is_object())
        .cloned();
    let mut merged = Map::new();
    if let Some(Value::Object(kind)) = &kind_value {
        for (key, value) in kind {
            merged.insert(key.clone(), value.clone());
        }
    }
    if let Some(object) = parsed.as_object() {
        for (key, value) in object {
            if key != "kind" {
                merged.insert(key.clone(), value.clone());
            }
        }
    }
    let raw_type = parsed
        .get("type")
        .and_then(Value::as_str)
        .or_else(|| {
            kind_value
                .as_ref()
                .and_then(|kind| kind.get("type"))
                .and_then(Value::as_str)
        })
        .map(str::to_owned)
        .unwrap_or_else(|| {
            if raw.event.is_empty() {
                "message".to_owned()
            } else {
                raw.event.clone()
            }
        });
    let mut kind = raw_type.replace('_', ".");
    if kind == "message" && !raw.event.is_empty() && raw.event != "message" {
        kind = raw.event.clone();
    }
    merged.insert("type".to_owned(), Value::String(kind.clone()));
    if let Some(id) = &raw.id
        && let Ok(seq) = id.parse::<u64>()
        && !merged.contains_key("seq")
    {
        merged.insert("seq".to_owned(), json!(seq));
    }
    RunEvent {
        kind,
        value: Value::Object(merged),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    async fn spawn_http(status: &'static str, body: &'static str) -> (String, Arc<Mutex<String>>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let request_text = Arc::new(Mutex::new(String::new()));
        let captured = request_text.clone();
        tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut buffer = [0u8; 8192];
            let read = socket.read(&mut buffer).await.unwrap_or(0);
            *captured.lock().unwrap() = String::from_utf8_lossy(&buffer[..read]).into_owned();
            let response = format!(
                "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = socket.write_all(response.as_bytes()).await;
        });
        (format!("http://{address}"), request_text)
    }

    #[tokio::test]
    async fn request_sends_bearer_and_space_headers() {
        let (base, captured) = spawn_http("200 OK", r#"[{"id":"s1"}]"#).await;
        let api = Api::new(base, Some("token-1".to_owned()), Some("space-1".to_owned()));
        let sessions = api.get("/sessions", &[]).await.unwrap();
        assert_eq!(sessions[0]["id"], "s1");
        let request = captured.lock().unwrap().to_ascii_lowercase();
        assert!(request.contains("authorization: bearer token-1"));
        assert!(request.contains("x-lanting-space: space-1"));
        assert!(request.starts_with("get /sessions http/1.1"));
    }

    #[tokio::test]
    async fn api_error_surfaces_gateway_code() {
        let (base, _) = spawn_http(
            "401 Unauthorized",
            r#"{"code":"unauthorized","message":"missing token"}"#,
        )
        .await;
        let api = Api::new(base, None, None);
        let error = api.get("/me", &[]).await.unwrap_err().to_string();
        assert!(error.contains("401"));
        assert!(error.contains("unauthorized"));
    }

    #[test]
    fn normalize_run_event_accepts_rust_envelope() {
        let event = SseEvent {
            id: Some("2".to_owned()),
            event: "message.delta".to_owned(),
            data: r#"{"run_id":"r1","seq":2,"kind":{"type":"message_delta","text":"hi"}}"#
                .to_owned(),
        };
        let normalized = normalize_run_event(&event);
        assert_eq!(normalized.kind, "message.delta");
        assert_eq!(normalized.text(), Some("hi"));
        assert_eq!(normalized.string("run_id"), Some("r1"));
    }

    #[test]
    fn sse_parser_handles_crlf_and_multiline_data() {
        let mut buffer = b"id: 1\r\nevent: message.delta\r\ndata: a\r\ndata: b\r\n\r\n".to_vec();
        let frame = take_sse_frame(&mut buffer).unwrap();
        let event = parse_sse_frame(&frame).unwrap();
        assert_eq!(event.id.as_deref(), Some("1"));
        assert_eq!(event.event, "message.delta");
        assert_eq!(event.data, "a\nb");
    }
}
