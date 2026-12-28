//! Minimal MCP JSON-RPC clients and tool bridge.

use std::collections::HashMap;
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use lanting_provider::ToolSpec;
use lanting_tools::{ApprovalPolicy, ToolContext, ToolError, ToolExecutor, ToolOutput};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use thiserror::Error;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin, ChildStdout, Command};
use tokio::sync::Mutex as AsyncMutex;

pub mod oauth;

/// MCP client error.
#[derive(Clone, Debug, Error, PartialEq, Eq)]
pub enum McpError {
    /// Transport or process failure.
    #[error("mcp transport error: {0}")]
    Transport(String),
    /// Invalid JSON-RPC response.
    #[error("mcp protocol error: {0}")]
    Protocol(String),
    /// MCP server returned an error.
    #[error("mcp server error {code}: {message}")]
    Server {
        /// JSON-RPC error code.
        code: i64,
        /// JSON-RPC error message.
        message: String,
    },
}

/// MCP tool manifest entry.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct McpTool {
    /// Tool name inside the server.
    pub name: String,
    /// Description.
    #[serde(default)]
    pub description: String,
    /// JSON input schema.
    #[serde(default)]
    pub input_schema: Value,
}

/// A resource link returned by an MCP tool result.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct McpResourceLink {
    /// Resource URI.
    pub uri: String,
    /// Display name.
    #[serde(default)]
    pub name: String,
    /// Optional description.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// MIME type, when known.
    #[serde(default, rename = "mimeType", skip_serializing_if = "Option::is_none")]
    pub mime_type: Option<String>,
}

struct ParsedToolResult {
    texts: Vec<String>,
    images: Vec<String>,
    resources: Vec<McpResourceLink>,
    structured: Option<Value>,
}

fn parse_tool_result(result: &Value) -> ParsedToolResult {
    let mut parsed = ParsedToolResult {
        texts: Vec::new(),
        images: Vec::new(),
        resources: Vec::new(),
        structured: result
            .get("structuredContent")
            .or_else(|| result.get("structured_content"))
            .cloned(),
    };
    if let Some(items) = result.get("content").and_then(Value::as_array) {
        for item in items {
            match item.get("type").and_then(Value::as_str) {
                Some("text") => {
                    if let Some(text) = item.get("text").and_then(Value::as_str) {
                        parsed.texts.push(text.to_owned());
                    }
                }
                Some("image") => {
                    if let (Some(data), Some(mime)) = (
                        item.get("data").and_then(Value::as_str),
                        item.get("mimeType").and_then(Value::as_str),
                    ) {
                        parsed.images.push(format!("data:{mime};base64,{data}"));
                    }
                }
                Some("resource_link") => {
                    if let Some(uri) = item.get("uri").and_then(Value::as_str) {
                        parsed.resources.push(McpResourceLink {
                            uri: uri.to_owned(),
                            name: item
                                .get("name")
                                .and_then(Value::as_str)
                                .unwrap_or(uri)
                                .to_owned(),
                            description: item
                                .get("description")
                                .and_then(Value::as_str)
                                .map(str::to_owned),
                            mime_type: item
                                .get("mimeType")
                                .and_then(Value::as_str)
                                .map(str::to_owned),
                        });
                    }
                }
                Some("resource") => {
                    let Some(resource) = item.get("resource") else {
                        continue;
                    };
                    let uri = resource
                        .get("uri")
                        .and_then(Value::as_str)
                        .unwrap_or_default();
                    let mime = resource.get("mimeType").and_then(Value::as_str);
                    if let Some(text) = resource.get("text").and_then(Value::as_str) {
                        parsed.texts.push(text.to_owned());
                    } else if let Some(blob) = resource.get("blob").and_then(Value::as_str)
                        && mime.is_some_and(|value| value.starts_with("image/"))
                    {
                        parsed.images.push(format!(
                            "data:{};base64,{blob}",
                            mime.unwrap_or("image/png")
                        ));
                    }
                    if !uri.is_empty() {
                        parsed.resources.push(McpResourceLink {
                            uri: uri.to_owned(),
                            name: resource
                                .get("name")
                                .and_then(Value::as_str)
                                .unwrap_or(uri)
                                .to_owned(),
                            description: resource
                                .get("description")
                                .and_then(Value::as_str)
                                .map(str::to_owned),
                            mime_type: mime.map(str::to_owned),
                        });
                    }
                }
                _ => {}
            }
        }
    }
    parsed
}

/// JSON-RPC MCP client.
#[async_trait]
pub trait McpClient: Send + Sync {
    /// Calls one MCP method.
    async fn request(&self, method: &str, params: Value) -> Result<Value, McpError>;
}

/// HTTP streamable MCP client.
pub struct HttpMcpClient {
    client: reqwest::Client,
    url: String,
    bearer: Option<String>,
    next_id: Mutex<u64>,
}

impl HttpMcpClient {
    /// Creates a client for an HTTP MCP endpoint.
    pub fn new(url: impl Into<String>, bearer: Option<String>) -> Self {
        Self {
            client: reqwest::Client::new(),
            url: url.into(),
            bearer,
            next_id: Mutex::new(0),
        }
    }
}

#[async_trait]
impl McpClient for HttpMcpClient {
    async fn request(&self, method: &str, params: Value) -> Result<Value, McpError> {
        let id = {
            let mut next = self.next_id.lock().unwrap();
            *next += 1;
            *next
        };
        let body = json!({"jsonrpc":"2.0","id":id,"method":method,"params":params});
        let mut request = self.client.post(&self.url).json(&body);
        if let Some(token) = &self.bearer {
            request = request.bearer_auth(token);
        }
        let response = request
            .send()
            .await
            .and_then(reqwest::Response::error_for_status)
            .map_err(|err| McpError::Transport(err.to_string()))?;
        let content_type = response
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|value| value.to_str().ok())
            .unwrap_or("")
            .to_owned();
        let text = response
            .text()
            .await
            .map_err(|err| McpError::Transport(err.to_string()))?;
        let payload = if content_type.contains("text/event-stream") {
            text.lines()
                .filter_map(|line| line.strip_prefix("data:"))
                .filter_map(|data| serde_json::from_str::<Value>(data.trim()).ok())
                .find(|value| value.get("id").and_then(Value::as_u64) == Some(id))
                .ok_or_else(|| McpError::Protocol("SSE response had no matching id".to_owned()))?
        } else {
            serde_json::from_str::<Value>(&text)
                .map_err(|err| McpError::Protocol(err.to_string()))?
        };
        parse_response(payload)
    }
}

/// Stdio MCP client speaking newline-delimited JSON-RPC.
pub struct StdioMcpClient {
    child: Child,
    stdin: AsyncMutex<ChildStdin>,
    stdout: AsyncMutex<BufReader<ChildStdout>>,
    next_id: Mutex<u64>,
}

impl StdioMcpClient {
    /// Spawns an MCP server command.
    pub fn spawn(command: &str, args: &[String]) -> Result<Self, McpError> {
        let mut child = Command::new(command)
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .map_err(|err| McpError::Transport(err.to_string()))?;
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| McpError::Transport("missing child stdin".to_owned()))?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| McpError::Transport("missing child stdout".to_owned()))?;
        Ok(Self {
            child,
            stdin: AsyncMutex::new(stdin),
            stdout: AsyncMutex::new(BufReader::new(stdout)),
            next_id: Mutex::new(0),
        })
    }

    /// Terminates the child process.
    pub async fn kill(&mut self) {
        let _ = self.child.kill().await;
    }
}

#[async_trait]
impl McpClient for StdioMcpClient {
    async fn request(&self, method: &str, params: Value) -> Result<Value, McpError> {
        let id = {
            let mut next = self.next_id.lock().unwrap();
            *next += 1;
            *next
        };
        let line = serde_json::to_string(
            &json!({"jsonrpc":"2.0","id":id,"method":method,"params":params}),
        )
        .map_err(|err| McpError::Protocol(err.to_string()))?;
        let mut stdin = self.stdin.lock().await;
        stdin
            .write_all(line.as_bytes())
            .await
            .map_err(|err| McpError::Transport(err.to_string()))?;
        stdin
            .write_all(b"\n")
            .await
            .map_err(|err| McpError::Transport(err.to_string()))?;
        stdin
            .flush()
            .await
            .map_err(|err| McpError::Transport(err.to_string()))?;
        drop(stdin);

        let mut stdout = self.stdout.lock().await;
        let mut line = String::new();
        loop {
            line.clear();
            let read = tokio::time::timeout(Duration::from_secs(30), stdout.read_line(&mut line))
                .await
                .map_err(|_| McpError::Transport("stdio MCP response timed out".to_owned()))?
                .map_err(|err| McpError::Transport(err.to_string()))?;
            if read == 0 {
                return Err(McpError::Transport("MCP server closed stdout".to_owned()));
            }
            let Ok(value) = serde_json::from_str::<Value>(&line) else {
                continue;
            };
            if value.get("id").and_then(Value::as_u64) == Some(id) {
                return parse_response(value);
            }
        }
    }
}

fn parse_response(payload: Value) -> Result<Value, McpError> {
    if let Some(error) = payload.get("error") {
        return Err(McpError::Server {
            code: error.get("code").and_then(Value::as_i64).unwrap_or(-32000),
            message: error
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or("unknown MCP error")
                .to_owned(),
        });
    }
    Ok(payload.get("result").cloned().unwrap_or(Value::Null))
}

/// Cached MCP toolset implementing the agent ToolExecutor.
pub struct McpToolset {
    server_name: String,
    client: Arc<dyn McpClient>,
    cache_ttl: Duration,
    cache: Mutex<Option<(Instant, Vec<McpTool>)>>,
    allowed_tools: Vec<String>,
    approval_policy: ApprovalPolicy,
}

impl McpToolset {
    /// Creates a cached toolset for one MCP server.
    pub fn new(server_name: impl Into<String>, client: Arc<dyn McpClient>) -> Self {
        Self {
            server_name: server_name.into(),
            client,
            cache_ttl: Duration::from_secs(60),
            cache: Mutex::new(None),
            allowed_tools: Vec::new(),
            approval_policy: ApprovalPolicy::Ask,
        }
    }

    /// Applies the space's tool allowlist and approval policy. An empty
    /// allowlist exposes every tool advertised by the server.
    pub fn with_policy(mut self, allowed_tools: Vec<String>, approval: ApprovalPolicy) -> Self {
        self.allowed_tools = allowed_tools;
        self.approval_policy = approval;
        self
    }

    /// Invalidates the manifest cache, e.g. after `notifications/tools/list_changed`.
    pub fn invalidate(&self) {
        *self.cache.lock().unwrap() = None;
    }

    /// Applies an MCP `notifications/tools/list_changed` notification.
    pub fn handle_notification(&self, method: &str) -> bool {
        if method == "notifications/tools/list_changed" {
            self.invalidate();
            true
        } else {
            false
        }
    }

    /// Lists MCP tools with caching.
    pub async fn tools(&self) -> Result<Vec<McpTool>, McpError> {
        if let Ok(cache) = self.cache.lock()
            && let Some((fetched_at, tools)) = cache.as_ref()
            && fetched_at.elapsed() < self.cache_ttl
        {
            return Ok(tools.clone());
        }
        let result = self.client.request("tools/list", json!({})).await?;
        let tools: Vec<McpTool> =
            serde_json::from_value(result.get("tools").cloned().unwrap_or_else(|| json!([])))
                .map_err(|err| McpError::Protocol(err.to_string()))?;
        if let Ok(mut cache) = self.cache.lock() {
            *cache = Some((Instant::now(), tools.clone()));
        }
        Ok(tools)
    }

    fn namespaced(&self, tool: &str) -> String {
        format!("mcp:{}:{tool}", self.server_name)
    }

    fn local_name<'a>(&self, name: &'a str) -> Option<&'a str> {
        let prefix = format!("mcp:{}:", self.server_name);
        name.strip_prefix(&prefix)
    }

    fn is_allowed(&self, tool: &str) -> bool {
        self.allowed_tools.is_empty() || self.allowed_tools.iter().any(|item| item == tool)
    }
}

#[async_trait]
impl ToolExecutor for McpToolset {
    fn specs(&self) -> Vec<ToolSpec> {
        // ToolExecutor::specs is synchronous; callers warm the cache before the
        // run. Returning cached specs keeps model requests non-blocking.
        let cached = self.cache.lock().ok().and_then(|cache| cache.clone());
        let mut specs = cached
            .map(|(_, tools)| {
                tools
                    .into_iter()
                    .filter(|tool| self.is_allowed(&tool.name))
                    .map(|tool| ToolSpec {
                        name: self.namespaced(&tool.name),
                        description: tool.description,
                        schema: tool.input_schema,
                    })
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        specs.sort_by(|a, b| a.name.cmp(&b.name));
        specs
    }

    fn approval(&self, name: &str) -> ApprovalPolicy {
        self.local_name(name)
            .filter(|local| self.is_allowed(local))
            .map_or(ApprovalPolicy::Deny, |_| self.approval_policy)
    }

    async fn execute(
        &self,
        _ctx: &ToolContext,
        name: &str,
        args: Value,
    ) -> Result<ToolOutput, ToolError> {
        let local = self
            .local_name(name)
            .filter(|local| self.is_allowed(local))
            .ok_or_else(|| ToolError::Unknown(name.to_owned()))?;
        let result = self
            .client
            .request("tools/call", json!({"name": local, "arguments": args}))
            .await
            .map_err(|err| ToolError::Daemon(err.to_string()))?;
        let is_error = result
            .get("isError")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let parsed = parse_tool_result(&result);
        let text = parsed.texts.join("\n");
        let has_app_data = parsed.structured.is_some() || !parsed.resources.is_empty();
        let content = if has_app_data {
            json!({
                "text": text,
                "structuredContent": parsed.structured,
                "resources": parsed.resources,
            })
            .to_string()
        } else if text.is_empty() {
            result.to_string()
        } else {
            text
        };
        Ok(ToolOutput {
            content,
            is_error,
            image_urls: parsed.images,
            video_urls: Vec::new(),
        })
    }
}

/// Aggregates several MCP toolsets under one ToolExecutor.
pub struct McpAggregator {
    sets: Vec<Arc<McpToolset>>,
}

impl McpAggregator {
    /// Creates an aggregator.
    pub fn new(sets: Vec<Arc<McpToolset>>) -> Self {
        Self { sets }
    }

    /// Warms every manifest cache.
    pub async fn warm(&self) -> Result<(), McpError> {
        for set in &self.sets {
            set.tools().await?;
        }
        Ok(())
    }
}

#[async_trait]
impl ToolExecutor for McpAggregator {
    fn specs(&self) -> Vec<ToolSpec> {
        let mut specs: Vec<_> = self.sets.iter().flat_map(|set| set.specs()).collect();
        specs.sort_by(|a, b| a.name.cmp(&b.name));
        specs
    }

    fn approval(&self, name: &str) -> ApprovalPolicy {
        self.sets
            .iter()
            .find(|set| set.local_name(name).is_some())
            .map(|set| set.approval(name))
            .unwrap_or(ApprovalPolicy::Deny)
    }

    async fn execute(
        &self,
        ctx: &ToolContext,
        name: &str,
        args: Value,
    ) -> Result<ToolOutput, ToolError> {
        let set = self
            .sets
            .iter()
            .find(|set| set.local_name(name).is_some())
            .ok_or_else(|| ToolError::Unknown(name.to_owned()))?;
        set.execute(ctx, name, args).await
    }
}

/// Composite executor combining local tools and MCP tools.
pub struct CompositeTools {
    executors: Vec<Arc<dyn ToolExecutor>>,
}

impl CompositeTools {
    /// Creates a composite executor.
    pub fn new(executors: Vec<Arc<dyn ToolExecutor>>) -> Self {
        Self { executors }
    }
}

#[async_trait]
impl ToolExecutor for CompositeTools {
    fn specs(&self) -> Vec<ToolSpec> {
        let mut specs: Vec<_> = self
            .executors
            .iter()
            .flat_map(|executor| executor.specs())
            .collect();
        specs.sort_by(|a, b| a.name.cmp(&b.name));
        specs
    }

    fn approval(&self, name: &str) -> ApprovalPolicy {
        self.executors
            .iter()
            .map(|executor| executor.approval(name))
            .find(|policy| *policy != ApprovalPolicy::Deny)
            .unwrap_or(ApprovalPolicy::Deny)
    }

    async fn execute(
        &self,
        ctx: &ToolContext,
        name: &str,
        args: Value,
    ) -> Result<ToolOutput, ToolError> {
        for executor in &self.executors {
            if executor.approval(name) != ApprovalPolicy::Deny {
                return executor.execute(ctx, name, args).await;
            }
        }
        Err(ToolError::Unknown(name.to_owned()))
    }
}

/// In-memory client used by tests and local discovery.
#[derive(Default)]
pub struct MemoryMcpClient {
    tools: Mutex<Vec<McpTool>>,
    calls: Mutex<HashMap<String, Value>>,
}

impl MemoryMcpClient {
    /// Creates a client with a fixed tool list.
    pub fn with_tools(tools: Vec<McpTool>) -> Self {
        Self {
            tools: Mutex::new(tools),
            calls: Mutex::new(HashMap::new()),
        }
    }
}

#[async_trait]
impl McpClient for MemoryMcpClient {
    async fn request(&self, method: &str, params: Value) -> Result<Value, McpError> {
        match method {
            "tools/list" => Ok(json!({"tools": *self.tools.lock().unwrap()})),
            "tools/call" => {
                let name = params
                    .get("name")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned();
                self.calls.lock().unwrap().insert(name.clone(), params);
                Ok(
                    json!({"content":[{"type":"text","text":format!("called {name}")}],"isError":false}),
                )
            }
            _ => Ok(json!({})),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn manifests_are_namespaced_and_calls_are_bridged() {
        let client = Arc::new(MemoryMcpClient::with_tools(vec![McpTool {
            name: "search".to_owned(),
            description: "Search docs".to_owned(),
            input_schema: json!({"type":"object"}),
        }]));
        let set = Arc::new(McpToolset::new("docs", client));
        set.tools().await.unwrap();
        assert_eq!(set.specs()[0].name, "mcp:docs:search");
        assert_eq!(set.approval("mcp:docs:search"), ApprovalPolicy::Ask);
        let output = set
            .execute(
                &ToolContext {
                    tenant_id: lanting_types::TenantId::new(uuid::Uuid::from_u128(1)),
                    space_id: lanting_types::SpaceId::new(uuid::Uuid::from_u128(2)),
                    session_id: lanting_types::SessionId::new(uuid::Uuid::from_u128(3)),
                    run_id: lanting_types::RunId::new(uuid::Uuid::from_u128(4)),
                    user_id: None,
                    computer_id: None,
                },
                "mcp:docs:search",
                json!({"q":"x"}),
            )
            .await
            .unwrap();
        assert_eq!(output.content, "called search");
    }

    #[tokio::test]
    async fn allowlist_and_notification_policy_are_enforced() {
        let client = Arc::new(MemoryMcpClient::with_tools(vec![
            McpTool {
                name: "search".to_owned(),
                description: "Search".to_owned(),
                input_schema: json!({"type":"object"}),
            },
            McpTool {
                name: "delete".to_owned(),
                description: "Delete".to_owned(),
                input_schema: json!({"type":"object"}),
            },
        ]));
        let set = McpToolset::new("docs", client)
            .with_policy(vec!["search".to_owned()], ApprovalPolicy::Auto);
        set.tools().await.unwrap();
        assert_eq!(set.specs().len(), 1);
        assert_eq!(set.approval("mcp:docs:search"), ApprovalPolicy::Auto);
        assert_eq!(set.approval("mcp:docs:delete"), ApprovalPolicy::Deny);
        assert!(set.handle_notification("notifications/tools/list_changed"));
        assert!(!set.handle_notification("notifications/resources/list_changed"));
    }

    struct StructuredMcpClient;

    #[async_trait]
    impl McpClient for StructuredMcpClient {
        async fn request(&self, _method: &str, _params: Value) -> Result<Value, McpError> {
            Ok(json!({
                "content": [
                    {"type": "text", "text": "Weather card"},
                    {"type": "image", "data": "QUJD", "mimeType": "image/png"},
                    {
                        "type": "resource_link",
                        "uri": "ui://weather/card",
                        "name": "Weather card",
                        "description": "Interactive forecast",
                        "mimeType": "text/html"
                    }
                ],
                "structuredContent": {"temperature": 21, "unit": "C"},
                "isError": false
            }))
        }
    }

    #[tokio::test]
    async fn structured_content_resources_and_images_are_preserved() {
        let set = McpToolset::new("weather", Arc::new(StructuredMcpClient));
        let output = set
            .execute(
                &ToolContext {
                    tenant_id: lanting_types::TenantId::new(uuid::Uuid::from_u128(1)),
                    space_id: lanting_types::SpaceId::new(uuid::Uuid::from_u128(2)),
                    session_id: lanting_types::SessionId::new(uuid::Uuid::from_u128(3)),
                    run_id: lanting_types::RunId::new(uuid::Uuid::from_u128(4)),
                    user_id: None,
                    computer_id: None,
                },
                "mcp:weather:forecast",
                json!({}),
            )
            .await
            .unwrap();
        assert_eq!(output.image_urls, vec!["data:image/png;base64,QUJD"]);
        let payload: Value = serde_json::from_str(&output.content).unwrap();
        assert_eq!(payload["text"], json!("Weather card"));
        assert_eq!(payload["structuredContent"]["temperature"], json!(21));
        assert_eq!(payload["resources"][0]["uri"], json!("ui://weather/card"));
        assert_eq!(payload["resources"][0]["name"], json!("Weather card"));
    }
}
