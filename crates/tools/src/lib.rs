//! Built-in tool abstraction, approval policy and remote-computer tools.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use chrono::{DateTime, NaiveTime, Utc};
use futures_util::StreamExt;
use lanting_computerd::browser::{BrowserRequest, BrowserResponse};
use lanting_computerd::ops::{ExecRequest, FsWriteRequest};
use lanting_knowledge::{SCHEMA_EMBEDDING_DIM, hybrid_search};
use lanting_model_resolver::ModelResolver;
use lanting_provider::{EmbedRequest, ModelRole, ToolSpec};
use lanting_skills::SkillRegistry;
use lanting_store::agent_actions::{AgentActionAuthType, StoredAgentAction};
use lanting_store::schedule::{ScheduleKind, ScheduleSpec};
use lanting_store::{AgentId, ComputerId, ScheduledTaskRow};
use lanting_store::{
    CollectionId, Store, agents, artifacts, goals, memories, messages, plans, runs, schedule,
    sessions, tasks,
};
use lanting_types::{RunId, SessionId, SpaceId, TenantId, UserId};
use serde_json::{Value, json};
use thiserror::Error;
use url::Url;

pub mod command_rules;
mod file_outputs;
mod github;
pub use file_outputs::FilePublishTool;
pub use github::{DEFAULT_GITHUB_API_URL, ENV_GITHUB_API_URL, GitHubReadTool, GitHubWriteTool};

/// Environment variable containing a SearXNG base URL for `web_search`.
pub const ENV_SEARXNG_URL: &str = "LANTING_SEARXNG_URL";
/// Comma-separated host allowlist enabling `web_fetch`.
pub const ENV_WEB_FETCH_HOSTS: &str = "LANTING_WEB_FETCH_HOSTS";
/// Optional bearer token sent to `computerd`.
pub const ENV_COMPUTERD_TOKEN: &str = "LANTING_COMPUTERD_TOKEN";
const MAX_FETCH_BYTES: usize = 512 * 1024;
const MAX_FETCH_CHARS: usize = 20_000;
const MAX_REDIRECTS: usize = 3;

/// Builds an HTTP client that authenticates to `computerd` when configured.
pub fn computerd_client_builder() -> reqwest::ClientBuilder {
    let mut headers = reqwest::header::HeaderMap::new();
    if let Ok(token) = std::env::var(ENV_COMPUTERD_TOKEN) {
        let token = token.trim();
        if !token.is_empty()
            && let Ok(value) = reqwest::header::HeaderValue::from_str(&format!("Bearer {token}"))
        {
            headers.insert(reqwest::header::AUTHORIZATION, value);
        }
    }
    reqwest::Client::builder().default_headers(headers)
}

/// Builds a standard `computerd` HTTP client.
pub fn computerd_client() -> reqwest::Client {
    computerd_client_builder()
        .build()
        .unwrap_or_else(|_| reqwest::Client::new())
}

/// Whether a tool may run automatically or needs human approval.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ApprovalPolicy {
    /// Execute without prompting.
    Auto,
    /// Persist a pending approval and wait for a decision.
    Ask,
    /// Refuse execution.
    Deny,
}

/// Approval decision for one concrete tool call.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ToolApproval {
    /// Policy to apply.
    pub policy: ApprovalPolicy,
    /// Optional reason when the call is denied.
    pub reason: Option<String>,
}

/// Per-run execution context passed to tools.
#[derive(Clone, Debug)]
pub struct ToolContext {
    /// Tenant of the run.
    pub tenant_id: TenantId,
    /// Space of the run.
    pub space_id: SpaceId,
    /// Session of the run.
    pub session_id: SessionId,
    /// Current run.
    pub run_id: RunId,
    /// User on whose behalf the run executes, when known.
    pub user_id: Option<UserId>,
    /// Custom Agent selected for the run, when any.
    pub agent_id: Option<AgentId>,
    /// Optional cloud computer attached to the run.
    pub computer_id: Option<ComputerId>,
    /// Optional project-local workspace root selected by the desktop client.
    pub workspace_root: Option<String>,
    /// Permission mode of the current run. Local execution validates that
    /// this value matches the only allowed execution target.
    pub permission_mode: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ToolFileOutput {
    pub name: String,
    pub mime: String,
    pub url: String,
}

/// Result returned to the model and persisted as a `tool_result`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ToolOutput {
    /// Text returned to the model.
    pub content: String,
    /// Whether execution failed.
    pub is_error: bool,
    /// Generated image URLs/data URLs to persist in the assistant message.
    pub image_urls: Vec<String>,
    /// Generated video URLs to persist in the assistant message.
    pub video_urls: Vec<String>,
    pub file_outputs: Vec<ToolFileOutput>,
}

/// Tool execution failure.
#[derive(Clone, Debug, Error, PartialEq, Eq)]
pub enum ToolError {
    /// Unknown tool name.
    #[error("unknown tool: {0}")]
    Unknown(String),
    /// Invalid arguments.
    #[error("invalid arguments: {0}")]
    InvalidArguments(String),
    /// No computer is attached to the run.
    #[error("no computer is attached to this run")]
    NoComputer,
    /// Remote daemon failure.
    #[error("computer daemon error: {0}")]
    Daemon(String),
}

/// One executable tool.
#[async_trait]
pub trait Tool: Send + Sync {
    /// Tool specification advertised to the model.
    fn spec(&self) -> ToolSpec;

    /// Approval policy.
    fn approval(&self) -> ApprovalPolicy;

    /// Executes the tool.
    async fn execute(&self, ctx: &ToolContext, args: Value) -> Result<ToolOutput, ToolError>;
}

/// Seam used by the agent runtime.
#[async_trait]
pub trait ToolExecutor: Send + Sync {
    /// Tool specifications for a model request.
    fn specs(&self) -> Vec<ToolSpec>;

    /// Approval policy for `name`.
    fn approval(&self, name: &str) -> ApprovalPolicy;

    /// Enriches the run context before tool selection.
    ///
    /// Stateless executors use the default implementation. Space-scoped
    /// executors can attach the remote computer selected for this run.
    async fn context_for(&self, ctx: ToolContext) -> ToolContext {
        ctx
    }

    /// Rejects an unusable run context before the first model request.
    async fn validate_context(&self, _ctx: &ToolContext) -> Result<(), String> {
        Ok(())
    }

    /// Tool specifications for one run context.
    ///
    /// The default preserves the original process-wide behaviour. Dynamic
    /// executors override this to expose only the tools configured for
    /// `ctx.space_id`.
    async fn specs_for(&self, _ctx: &ToolContext) -> Vec<ToolSpec> {
        self.specs()
    }

    /// Approval policy for `name` in one run context.
    async fn approval_for(&self, _ctx: &ToolContext, name: &str) -> ApprovalPolicy {
        self.approval(name)
    }

    /// Approval decision for one concrete call, including its arguments.
    async fn approval_for_call(
        &self,
        ctx: &ToolContext,
        name: &str,
        _args: &Value,
    ) -> ToolApproval {
        ToolApproval {
            policy: self.approval_for(ctx, name).await,
            reason: None,
        }
    }

    /// Executes one tool call.
    async fn execute(
        &self,
        ctx: &ToolContext,
        name: &str,
        args: Value,
    ) -> Result<ToolOutput, ToolError>;
}

/// Executor with no tools.
#[derive(Default)]
pub struct NoTools;

#[async_trait]
impl ToolExecutor for NoTools {
    fn specs(&self) -> Vec<ToolSpec> {
        Vec::new()
    }

    fn approval(&self, _name: &str) -> ApprovalPolicy {
        ApprovalPolicy::Deny
    }

    async fn execute(
        &self,
        _ctx: &ToolContext,
        name: &str,
        _args: Value,
    ) -> Result<ToolOutput, ToolError> {
        Err(ToolError::Unknown(name.to_owned()))
    }
}

/// Registry of named tools.
#[derive(Default)]
pub struct ToolRegistry {
    tools: HashMap<String, Arc<dyn Tool>>,
}

impl ToolRegistry {
    /// Creates an empty registry.
    pub fn new() -> Self {
        Self::default()
    }

    /// Registers one tool.
    pub fn register(mut self, tool: Arc<dyn Tool>) -> Self {
        self.tools.insert(tool.spec().name, tool);
        self
    }

    /// Registers the HTTP cloud-computer tools.
    pub fn with_computer_tools(mut self, base_url_template: impl Into<String>) -> Self {
        let template = base_url_template.into();
        self = self.register(Arc::new(ComputerExecTool::new(template.clone())));
        self = self.register(Arc::new(ComputerFsTool::new(template.clone())));
        self = self.register(Arc::new(BrowserTool::new(template)));
        self
    }

    /// Registers GitHub repository read and approval-gated write tools.
    pub fn with_github_tools(
        mut self,
        token: impl Into<String>,
        api_base_url: impl Into<String>,
    ) -> Self {
        let api = github::GitHubApi::new(token, api_base_url);
        self = self.register(Arc::new(GitHubReadTool::new(api.clone())));
        self = self.register(Arc::new(GitHubWriteTool::new(api)));
        self
    }

    /// Registers the progressive-disclosure `skill_load` tool.
    pub fn with_skills(mut self, registry: Arc<SkillRegistry>) -> Self {
        self = self.register(Arc::new(SkillLoadTool::new(registry, None)));
        self
    }

    /// Registers skills and materializes UTF-8 bundle files into the attached
    /// computer when a skill is loaded.
    pub fn with_skill_files(
        mut self,
        registry: Arc<SkillRegistry>,
        base_url_template: impl Into<String>,
    ) -> Self {
        self = self.register(Arc::new(SkillLoadTool::new(
            registry,
            Some(base_url_template.into()),
        )));
        self
    }

    /// Registers `spawn_agent` and `handoff` backed by the run store.
    pub fn with_team_tools(mut self, store: Store) -> Self {
        self = self.register(Arc::new(TeamTool::new(store.clone(), false)));
        self = self.register(Arc::new(TeamTool::new(store, true)));
        self
    }

    /// Registers the persistent canvas/artifact tool.
    pub fn with_artifacts(mut self, store: Store) -> Self {
        self = self.register(Arc::new(ArtifactTool::new(store)));
        self
    }

    /// Registers structured planning and durable-goal tools.
    pub fn with_plan_goal_tools(mut self, store: Store) -> Self {
        self = self.register(Arc::new(SavePlanDraftTool::new(store.clone())));
        self = self.register(Arc::new(ProposeGoalTool::new(store.clone())));
        self = self.register(Arc::new(ReportGoalProgressTool::new(store)));
        self
    }

    /// Registers the user-scoped automatic long-term memory tool.
    pub fn with_memory_tools(mut self, store: Store, embedder: Option<Arc<ModelResolver>>) -> Self {
        self = self.register(Arc::new(SaveMemoryTool::new(store, embedder)));
        self
    }

    /// Registers the automatic first-turn conversation title tool.
    pub fn with_chat_tools(mut self, store: Store) -> Self {
        self = self.register(Arc::new(ChatTitleTool::new(store)));
        self
    }

    /// Registers the natural-language scheduled-task tools.
    pub fn with_task_tools(mut self, store: Store) -> Self {
        self = self.register(Arc::new(ScheduleTaskTool::new(store.clone())));
        self = self.register(Arc::new(ListTasksTool::new(store.clone())));
        self = self.register(Arc::new(ManageTaskTool::new(store)));
        self
    }

    /// Registers the hybrid-retrieval `search_knowledge` tool.
    pub fn with_knowledge_search(
        mut self,
        store: Store,
        embedder: Option<Arc<ModelResolver>>,
    ) -> Self {
        self = self.register(Arc::new(KnowledgeSearchTool::new(store, embedder)));
        self
    }

    /// Registers web search/fetch tools when their open-source backends are
    /// configured. `web_search` needs a SearXNG JSON endpoint; `web_fetch`
    /// needs an explicit host allowlist.
    pub fn with_web_tools(mut self, searxng_url: Option<String>, fetch_hosts: Vec<String>) -> Self {
        let fetch_hosts = normalize_hosts(fetch_hosts);
        if let Some(base_url) = searxng_url
            .map(|value| value.trim().trim_end_matches('/').to_owned())
            .filter(|value| !value.is_empty())
        {
            self = self.register(Arc::new(WebSearchTool::new(base_url.clone())));
            self = self.register(Arc::new(DeepResearchTool::new(
                base_url,
                fetch_hosts.clone(),
            )));
        }
        if !fetch_hosts.is_empty() {
            self = self.register(Arc::new(WebFetchTool::new(fetch_hosts)));
        }
        self
    }

    /// Registers web tools from [`ENV_SEARXNG_URL`] and
    /// [`ENV_WEB_FETCH_HOSTS`].
    pub fn with_web_tools_from_env(self) -> Self {
        let searxng = std::env::var(ENV_SEARXNG_URL).ok();
        let hosts = std::env::var(ENV_WEB_FETCH_HOSTS)
            .unwrap_or_default()
            .split(',')
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_owned)
            .collect();
        self.with_web_tools(searxng, hosts)
    }
}

#[derive(Debug, serde::Deserialize)]
struct SearxResponse {
    #[serde(default)]
    results: Vec<SearxResult>,
}

#[derive(Debug, serde::Deserialize)]
struct SearxResult {
    title: String,
    url: String,
    #[serde(default)]
    content: String,
    #[serde(default)]
    engine: String,
}

struct WebSearchTool {
    base_url: String,
    client: reqwest::Client,
}

impl WebSearchTool {
    fn new(base_url: String) -> Self {
        Self {
            base_url,
            client: reqwest::Client::builder()
                .timeout(Duration::from_secs(12))
                .build()
                .unwrap_or_else(|_| reqwest::Client::new()),
        }
    }
}

#[async_trait]
impl Tool for WebSearchTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "web_search".to_owned(),
            description: "Search the public web through the configured SearXNG instance and return titles, URLs and snippets".to_owned(),
            schema: json!({
                "type": "object",
                "properties": {
                    "query": {"type": "string"},
                    "limit": {"type": "integer", "minimum": 1, "maximum": 10}
                },
                "required": ["query"]
            }),
        }
    }

    fn approval(&self) -> ApprovalPolicy {
        ApprovalPolicy::Auto
    }

    async fn execute(&self, _ctx: &ToolContext, args: Value) -> Result<ToolOutput, ToolError> {
        let query = args
            .get("query")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .ok_or_else(|| ToolError::InvalidArguments("query is required".to_owned()))?;
        let limit = args
            .get("limit")
            .and_then(Value::as_u64)
            .unwrap_or(5)
            .clamp(1, 10) as usize;
        let results = searx_search(&self.client, &self.base_url, query, limit).await?;
        let results: Vec<Value> = results
            .into_iter()
            .map(|item| {
                json!({
                    "title": item.title,
                    "url": item.url,
                    "snippet": item.content,
                    "engine": item.engine,
                })
            })
            .collect();
        Ok(ToolOutput {
            content: serde_json::to_string(&results)
                .map_err(|err| ToolError::Daemon(err.to_string()))?,
            is_error: false,
            image_urls: Vec::new(),
            video_urls: Vec::new(),
            file_outputs: Vec::new(),
        })
    }
}

async fn searx_search(
    client: &reqwest::Client,
    base_url: &str,
    query: &str,
    limit: usize,
) -> Result<Vec<SearxResult>, ToolError> {
    let response = client
        .get(format!("{}/search", base_url.trim_end_matches('/')))
        .query(&[("q", query), ("format", "json")])
        .send()
        .await
        .map_err(|err| ToolError::Daemon(err.to_string()))?
        .error_for_status()
        .map_err(|err| ToolError::Daemon(err.to_string()))?
        .json::<SearxResponse>()
        .await
        .map_err(|err| ToolError::Daemon(err.to_string()))?;
    Ok(response.results.into_iter().take(limit).collect())
}

struct WebFetchTool {
    client: reqwest::Client,
    hosts: Vec<String>,
}

#[derive(Debug)]
struct FetchedPage {
    url: String,
    content_type: String,
    text: String,
    truncated: bool,
}

impl WebFetchTool {
    fn new(hosts: Vec<String>) -> Self {
        Self {
            client: reqwest::Client::builder()
                .timeout(Duration::from_secs(15))
                .redirect(reqwest::redirect::Policy::none())
                .build()
                .unwrap_or_else(|_| reqwest::Client::new()),
            hosts,
        }
    }

    async fn fetch(&self, raw_url: &str) -> Result<ToolOutput, ToolError> {
        let page = fetch_page(&self.client, &self.hosts, raw_url).await?;
        Ok(ToolOutput {
            content: json!({
                "url": page.url,
                "content_type": page.content_type,
                "text": page.text,
                "truncated": page.truncated,
            })
            .to_string(),
            is_error: false,
            image_urls: Vec::new(),
            video_urls: Vec::new(),
            file_outputs: Vec::new(),
        })
    }
}

fn host_allowed(hosts: &[String], host: &str) -> bool {
    let host = host.trim_end_matches('.').to_ascii_lowercase();
    hosts.iter().any(|allowed| {
        host == *allowed
            || host
                .strip_suffix(allowed)
                .is_some_and(|prefix| prefix.ends_with('.'))
    })
}

async fn fetch_page(
    client: &reqwest::Client,
    hosts: &[String],
    raw_url: &str,
) -> Result<FetchedPage, ToolError> {
    let mut url =
        Url::parse(raw_url).map_err(|err| ToolError::InvalidArguments(err.to_string()))?;
    for redirect in 0..=MAX_REDIRECTS {
        if !matches!(url.scheme(), "http" | "https") {
            return Err(ToolError::InvalidArguments(
                "only http and https URLs are allowed".to_owned(),
            ));
        }
        let host = url
            .host_str()
            .ok_or_else(|| ToolError::InvalidArguments("URL has no host".to_owned()))?;
        if !host_allowed(hosts, host) {
            return Err(ToolError::InvalidArguments(format!(
                "host {host} is not in LANTING_WEB_FETCH_HOSTS"
            )));
        }
        let response = client
            .get(url.clone())
            .send()
            .await
            .map_err(|err| ToolError::Daemon(err.to_string()))?;
        if response.status().is_redirection() {
            if redirect == MAX_REDIRECTS {
                return Err(ToolError::Daemon("too many redirects".to_owned()));
            }
            let location = response
                .headers()
                .get(reqwest::header::LOCATION)
                .and_then(|value| value.to_str().ok())
                .ok_or_else(|| ToolError::Daemon("redirect has no Location".to_owned()))?;
            url = url
                .join(location)
                .map_err(|err| ToolError::Daemon(err.to_string()))?;
            continue;
        }
        if !response.status().is_success() {
            return Err(ToolError::Daemon(format!(
                "upstream returned HTTP {}",
                response.status()
            )));
        }
        let content_type = response
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|value| value.to_str().ok())
            .unwrap_or("text/plain")
            .to_ascii_lowercase();
        let mut bytes = Vec::new();
        let mut truncated = false;
        let mut stream = response.bytes_stream();
        while let Some(chunk) = stream.next().await {
            let chunk = chunk.map_err(|err| ToolError::Daemon(err.to_string()))?;
            let remaining = MAX_FETCH_BYTES.saturating_sub(bytes.len());
            if chunk.len() > remaining {
                bytes.extend_from_slice(&chunk[..remaining]);
                truncated = true;
                break;
            }
            bytes.extend_from_slice(&chunk);
        }
        let raw = String::from_utf8_lossy(&bytes);
        let text = if content_type.contains("html") {
            html_to_text(&raw)
        } else if content_type.starts_with("text/")
            || content_type.contains("json")
            || content_type.contains("xml")
        {
            raw.trim().to_owned()
        } else {
            return Err(ToolError::Daemon(format!(
                "unsupported content type {content_type}"
            )));
        };
        let (text, char_truncated) = truncate_chars(&text, MAX_FETCH_CHARS);
        return Ok(FetchedPage {
            url: url.to_string(),
            content_type,
            text,
            truncated: truncated || char_truncated,
        });
    }
    Err(ToolError::Daemon("too many redirects".to_owned()))
}

#[async_trait]
impl Tool for WebFetchTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "web_fetch".to_owned(),
            description:
                "Fetch a public web page from an allowlisted host and return bounded plain text"
                    .to_owned(),
            schema: json!({
                "type": "object",
                "properties": {"url": {"type": "string"}},
                "required": ["url"]
            }),
        }
    }

    fn approval(&self) -> ApprovalPolicy {
        ApprovalPolicy::Auto
    }

    async fn execute(&self, _ctx: &ToolContext, args: Value) -> Result<ToolOutput, ToolError> {
        let url = args
            .get("url")
            .and_then(Value::as_str)
            .ok_or_else(|| ToolError::InvalidArguments("url is required".to_owned()))?;
        self.fetch(url).await
    }
}

const DEEP_RESEARCH_MAX_SOURCES: usize = 8;
const DEEP_RESEARCH_EXCERPT_CHARS: usize = 1_200;

struct DeepResearchTool {
    base_url: String,
    fetch_hosts: Vec<String>,
    search_client: reqwest::Client,
    fetch_client: reqwest::Client,
}

impl DeepResearchTool {
    fn new(base_url: String, fetch_hosts: Vec<String>) -> Self {
        Self {
            base_url,
            fetch_hosts,
            search_client: reqwest::Client::builder()
                .timeout(Duration::from_secs(12))
                .build()
                .unwrap_or_else(|_| reqwest::Client::new()),
            fetch_client: reqwest::Client::builder()
                .timeout(Duration::from_secs(15))
                .redirect(reqwest::redirect::Policy::none())
                .build()
                .unwrap_or_else(|_| reqwest::Client::new()),
        }
    }
}

#[async_trait]
impl Tool for DeepResearchTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "deep_research".to_owned(),
            description: "Run a multi-query web research pass: search several angles, fetch allowlisted pages, deduplicate sources and return a cited evidence digest".to_owned(),
            schema: json!({
                "type": "object",
                "properties": {
                    "query": {"type": "string"},
                    "depth": {"type": "integer", "minimum": 1, "maximum": 3},
                    "max_sources": {"type": "integer", "minimum": 3, "maximum": 8}
                },
                "required": ["query"]
            }),
        }
    }

    fn approval(&self) -> ApprovalPolicy {
        ApprovalPolicy::Auto
    }

    async fn execute(&self, _ctx: &ToolContext, args: Value) -> Result<ToolOutput, ToolError> {
        let query = args
            .get("query")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .ok_or_else(|| ToolError::InvalidArguments("query is required".to_owned()))?;
        let depth = args
            .get("depth")
            .and_then(Value::as_u64)
            .unwrap_or(2)
            .clamp(1, 3) as u8;
        let max_sources = args
            .get("max_sources")
            .and_then(Value::as_u64)
            .unwrap_or(5)
            .clamp(3, DEEP_RESEARCH_MAX_SOURCES as u64) as usize;
        let queries = research_queries(query, depth);
        let mut seen = std::collections::HashSet::new();
        let mut sources: Vec<SearxResult> = Vec::new();
        let mut failures = Vec::new();
        for search_query in &queries {
            match searx_search(
                &self.search_client,
                &self.base_url,
                search_query,
                max_sources,
            )
            .await
            {
                Ok(results) => {
                    for item in results {
                        let key = item.url.trim_end_matches('/').to_owned();
                        if key.is_empty() || !seen.insert(key) {
                            continue;
                        }
                        sources.push(item);
                        if sources.len() >= max_sources {
                            break;
                        }
                    }
                }
                Err(err) => failures.push(format!("{search_query}: {err}")),
            }
            if sources.len() >= max_sources {
                break;
            }
        }
        if sources.is_empty() {
            return Err(ToolError::Daemon(format!(
                "deep research search failed: {}",
                failures.join("; ")
            )));
        }
        let fetches = sources.iter().map(|source| {
            let client = self.fetch_client.clone();
            let hosts = self.fetch_hosts.clone();
            let url = source.url.clone();
            async move {
                if hosts.is_empty() {
                    return None;
                }
                let host = Url::parse(&url)
                    .ok()
                    .and_then(|parsed| parsed.host_str().map(str::to_owned))?;
                if !host_allowed(&hosts, &host) {
                    return None;
                }
                fetch_page(&client, &hosts, &url).await.ok()
            }
        });
        let fetched = futures_util::future::join_all(fetches).await;
        let mut out_sources = Vec::with_capacity(sources.len());
        let mut fetched_count = 0usize;
        for (index, (source, page)) in sources.into_iter().zip(fetched).enumerate() {
            let did_fetch = page.is_some();
            if did_fetch {
                fetched_count += 1;
            }
            let excerpt = page
                .as_ref()
                .map(|page| truncate_chars(&page.text, DEEP_RESEARCH_EXCERPT_CHARS).0)
                .filter(|text| !text.trim().is_empty())
                .unwrap_or_else(|| truncate_chars(&source.content, DEEP_RESEARCH_EXCERPT_CHARS).0);
            out_sources.push(json!({
                "id": index + 1,
                "title": source.title,
                "url": source.url,
                "engine": source.engine,
                "snippet": source.content,
                "excerpt": excerpt,
                "fetched": did_fetch,
            }));
        }
        let content = json!({
            "query": query,
            "queries": queries,
            "source_count": out_sources.len(),
            "fetched_count": fetched_count,
            "sources": out_sources,
            "guidance": "Synthesize a structured answer from these sources. Cite each claim with its [id] (for example [1]) and list the cited URLs at the end.",
        });
        Ok(ToolOutput {
            content: content.to_string(),
            is_error: false,
            image_urls: Vec::new(),
            video_urls: Vec::new(),
            file_outputs: Vec::new(),
        })
    }
}

fn research_queries(query: &str, depth: u8) -> Vec<String> {
    let base = query.trim();
    let mut queries = vec![base.to_owned()];
    if depth >= 2 {
        queries.push(format!("{base} analysis"));
    }
    if depth >= 3 {
        queries.push(format!("{base} latest research"));
        queries.push(format!("{base} limitations and criticism"));
    }
    queries
}

fn normalize_hosts(hosts: Vec<String>) -> Vec<String> {
    let mut normalized: Vec<String> = hosts
        .into_iter()
        .map(|host| {
            host.trim()
                .trim_start_matches('.')
                .trim_end_matches('.')
                .to_ascii_lowercase()
        })
        .filter(|host| !host.is_empty())
        .collect();
    normalized.sort();
    normalized.dedup();
    normalized
}

fn truncate_chars(value: &str, max: usize) -> (String, bool) {
    if value.chars().count() <= max {
        return (value.to_owned(), false);
    }
    (value.chars().take(max).collect(), true)
}

fn html_to_text(html: &str) -> String {
    let mut text = strip_element(html, "script");
    text = strip_element(&text, "style");
    let mut without_tags = String::with_capacity(text.len());
    let mut in_tag = false;
    for ch in text.chars() {
        match ch {
            '<' => {
                in_tag = true;
                without_tags.push(' ');
            }
            '>' => {
                in_tag = false;
                without_tags.push(' ');
            }
            _ if !in_tag => without_tags.push(ch),
            _ => {}
        }
    }
    let decoded = without_tags
        .replace("&nbsp;", " ")
        .replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&#x27;", "'");
    decoded.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn strip_element(input: &str, tag: &str) -> String {
    let lower = input.to_ascii_lowercase();
    let open = format!("<{tag}");
    let close = format!("</{tag}>");
    let mut out = String::with_capacity(input.len());
    let mut cursor = 0usize;
    while let Some(relative_start) = lower[cursor..].find(&open) {
        let start = cursor + relative_start;
        out.push_str(&input[cursor..start]);
        let Some(open_end_rel) = lower[start..].find('>') else {
            return out;
        };
        let body_start = start + open_end_rel + 1;
        let Some(close_rel) = lower[body_start..].find(&close) else {
            return out;
        };
        cursor = body_start + close_rel + close.len();
    }
    out.push_str(&input[cursor..]);
    out
}

struct KnowledgeSearchTool {
    store: Store,
    embedder: Option<Arc<ModelResolver>>,
}

fn knowledge_collections_from_budget(budget: &Value) -> Vec<CollectionId> {
    let mut selected = Vec::new();
    if let Some(values) = budget
        .get("knowledge_collection_ids")
        .and_then(Value::as_array)
    {
        for value in values {
            let Some(id) = value
                .as_str()
                .and_then(|raw| raw.parse::<CollectionId>().ok())
            else {
                continue;
            };
            if !selected.contains(&id) {
                selected.push(id);
            }
        }
    }
    selected
}

struct SaveMemoryTool {
    store: Store,
    embedder: Option<Arc<ModelResolver>>,
}

struct ChatTitleTool {
    store: Store,
}

struct ScheduleTaskTool {
    store: Store,
}

struct ListTasksTool {
    store: Store,
}

struct ManageTaskTool {
    store: Store,
}

enum HttpActionAuth {
    None,
    Bearer(String),
    ApiKey {
        name: String,
        location: String,
        value: String,
    },
}

/// One custom HTTP Action attached to an Agent.
pub struct HttpActionTool {
    action: StoredAgentAction,
    auth: HttpActionAuth,
    client: reqwest::Client,
}

impl HttpActionTool {
    /// Builds an executable tool from a stored Action and decrypted secret.
    pub fn new(action: StoredAgentAction, secret: Option<String>) -> Result<Self, String> {
        let method = action.method.trim().to_ascii_uppercase();
        if !matches!(
            method.as_str(),
            "GET" | "POST" | "PUT" | "PATCH" | "DELETE" | "HEAD"
        ) {
            return Err(format!("unsupported action HTTP method {method}"));
        }
        validate_action_url(&action.url)?;
        let auth = match action.auth_type {
            AgentActionAuthType::None => HttpActionAuth::None,
            AgentActionAuthType::Bearer | AgentActionAuthType::OAuth => HttpActionAuth::Bearer(
                secret
                    .filter(|value| !value.is_empty())
                    .ok_or_else(|| "bearer action token is missing".to_owned())?,
            ),
            AgentActionAuthType::ApiKey => {
                let name = action
                    .auth_name
                    .clone()
                    .filter(|value| !value.trim().is_empty())
                    .ok_or_else(|| "API-key action name is missing".to_owned())?;
                let location = action
                    .auth_location
                    .clone()
                    .unwrap_or_else(|| "header".to_owned());
                if !matches!(location.as_str(), "header" | "query") {
                    return Err("API-key action location must be header or query".to_owned());
                }
                if location == "header" {
                    reqwest::header::HeaderName::from_bytes(name.as_bytes())
                        .map_err(|err| err.to_string())?;
                }
                HttpActionAuth::ApiKey {
                    name,
                    location,
                    value: secret
                        .filter(|value| !value.is_empty())
                        .ok_or_else(|| "API-key action secret is missing".to_owned())?,
                }
            }
        };
        for parameter in &action.parameters {
            if parameter.location == "header" {
                reqwest::header::HeaderName::from_bytes(parameter.name.as_bytes())
                    .map_err(|err| format!("invalid action header {}: {err}", parameter.name))?;
            }
        }
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(30))
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|err| err.to_string())?;
        Ok(Self {
            action: StoredAgentAction { method, ..action },
            auth,
            client,
        })
    }

    fn schema(&self) -> Value {
        let mut properties = serde_json::Map::new();
        let mut required = Vec::new();
        for parameter in &self.action.parameters {
            let mut schema = parameter.schema.clone();
            if let Some(object) = schema.as_object_mut()
                && let Some(description) = &parameter.description
            {
                object
                    .entry("description")
                    .or_insert_with(|| json!(description));
            }
            properties.insert(parameter.name.clone(), schema);
            if parameter.required {
                required.push(json!(parameter.name));
            }
        }
        if let Some(body) = &self.action.request_body {
            properties.insert("body".to_owned(), body.clone());
            if self.action.request_body_required {
                required.push(json!("body"));
            }
        }
        json!({
            "type": "object",
            "properties": properties,
            "required": required
        })
    }

    fn render_url(&self, args: &Value) -> Result<url::Url, ToolError> {
        let mut rendered = self.action.url.clone();
        for parameter in &self.action.parameters {
            let Some(value) = args.get(&parameter.name) else {
                if parameter.required {
                    return Err(ToolError::InvalidArguments(format!(
                        "{} is required",
                        parameter.name
                    )));
                }
                continue;
            };
            if parameter.location == "path" {
                let value = argument_string(value);
                let encoded = url::form_urlencoded::byte_serialize(value.as_bytes())
                    .collect::<String>()
                    .replace('+', "%20");
                rendered = rendered.replace(&format!("{{{}}}", parameter.name), &encoded);
            }
        }
        if rendered.contains('{') || rendered.contains('}') {
            return Err(ToolError::InvalidArguments(
                "an action URL path parameter is missing".to_owned(),
            ));
        }
        let mut url = validate_action_url(&rendered)
            .map_err(|message| ToolError::InvalidArguments(message.to_owned()))?;
        {
            let mut query = url.query_pairs_mut();
            for parameter in &self.action.parameters {
                if parameter.location != "query" {
                    continue;
                }
                if let Some(value) = args.get(&parameter.name) {
                    query.append_pair(&parameter.name, &argument_string(value));
                }
            }
            if let HttpActionAuth::ApiKey {
                name,
                location,
                value,
            } = &self.auth
                && location == "query"
            {
                query.append_pair(name, value);
            }
        }
        Ok(url)
    }
}

#[async_trait]
impl Tool for HttpActionTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: format!("action:{}", self.action.name),
            description: self.action.description.clone(),
            schema: self.schema(),
        }
    }

    fn approval(&self) -> ApprovalPolicy {
        if matches!(self.action.method.as_str(), "GET" | "HEAD") {
            ApprovalPolicy::Auto
        } else {
            ApprovalPolicy::Ask
        }
    }

    async fn execute(&self, _ctx: &ToolContext, args: Value) -> Result<ToolOutput, ToolError> {
        if !args.is_object() {
            return Err(ToolError::InvalidArguments(
                "action arguments must be an object".to_owned(),
            ));
        }
        let url = self.render_url(&args)?;
        validate_action_destination(&url).await?;
        let method = reqwest::Method::from_bytes(self.action.method.as_bytes())
            .map_err(|err| ToolError::InvalidArguments(err.to_string()))?;
        let mut request = self.client.request(method.clone(), url);
        for parameter in &self.action.parameters {
            if parameter.location != "header" {
                continue;
            }
            if let Some(value) = args.get(&parameter.name) {
                let name = reqwest::header::HeaderName::from_bytes(parameter.name.as_bytes())
                    .map_err(|err| ToolError::InvalidArguments(err.to_string()))?;
                let value = reqwest::header::HeaderValue::from_str(&argument_string(value))
                    .map_err(|err| ToolError::InvalidArguments(err.to_string()))?;
                request = request.header(name, value);
            }
        }
        match &self.auth {
            HttpActionAuth::None => {}
            HttpActionAuth::Bearer(secret) => {
                let value = reqwest::header::HeaderValue::from_str(&format!("Bearer {secret}"))
                    .map_err(|err| ToolError::InvalidArguments(err.to_string()))?;
                request = request.header(reqwest::header::AUTHORIZATION, value);
            }
            HttpActionAuth::ApiKey {
                name,
                location,
                value,
            } if location == "header" => {
                let name = reqwest::header::HeaderName::from_bytes(name.as_bytes())
                    .map_err(|err| ToolError::InvalidArguments(err.to_string()))?;
                let value = reqwest::header::HeaderValue::from_str(value)
                    .map_err(|err| ToolError::InvalidArguments(err.to_string()))?;
                request = request.header(name, value);
            }
            HttpActionAuth::ApiKey { .. } => {}
        }
        if !matches!(method, reqwest::Method::GET | reqwest::Method::HEAD)
            && let Some(body) = args.get("body")
        {
            request = request.json(body);
        }
        let response = request
            .send()
            .await
            .map_err(|err| ToolError::Daemon(err.to_string()))?;
        let status = response.status();
        let content_type = response
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|value| value.to_str().ok())
            .unwrap_or("")
            .to_owned();
        let bytes = response
            .bytes()
            .await
            .map_err(|err| ToolError::Daemon(err.to_string()))?;
        let text = String::from_utf8_lossy(&bytes[..bytes.len().min(1024 * 1024)]).into_owned();
        let body = if content_type.contains("json") {
            serde_json::from_str::<Value>(&text).unwrap_or_else(|_| json!(text))
        } else {
            json!(text)
        };
        Ok(ToolOutput {
            content: json!({
                "status": status.as_u16(),
                "ok": status.is_success(),
                "body": body
            })
            .to_string(),
            is_error: !status.is_success(),
            image_urls: Vec::new(),
            video_urls: Vec::new(),
            file_outputs: Vec::new(),
        })
    }
}

fn argument_string(value: &Value) -> String {
    match value {
        Value::String(value) => value.clone(),
        other => other.to_string(),
    }
}

fn validate_action_url(raw: &str) -> Result<url::Url, String> {
    let parsed = url::Url::parse(raw).map_err(|err| err.to_string())?;
    if !matches!(parsed.scheme(), "http" | "https")
        || !parsed.username().is_empty()
        || parsed.password().is_some()
    {
        return Err("action URL must be http(s) without embedded credentials".to_owned());
    }
    let host = parsed
        .host_str()
        .ok_or_else(|| "action URL has no host".to_owned())?;
    if host.eq_ignore_ascii_case("localhost") {
        return Err("action URL must not target localhost".to_owned());
    }
    if let Ok(ip) = host.parse::<std::net::IpAddr>()
        && action_ip_blocked(ip)
    {
        return Err("action URL must not target a private or loopback address".to_owned());
    }
    Ok(parsed)
}

fn action_ip_blocked(ip: std::net::IpAddr) -> bool {
    match ip {
        std::net::IpAddr::V4(ip) => {
            ip.is_loopback()
                || ip.is_private()
                || ip.is_link_local()
                || ip.is_unspecified()
                || ip.is_multicast()
        }
        std::net::IpAddr::V6(ip) => {
            ip.is_loopback()
                || ip.is_unique_local()
                || ip.is_unicast_link_local()
                || ip.is_unspecified()
                || ip.is_multicast()
        }
    }
}

async fn validate_action_destination(url: &url::Url) -> Result<(), ToolError> {
    let host = url
        .host_str()
        .ok_or_else(|| ToolError::InvalidArguments("action URL has no host".to_owned()))?;
    if host.parse::<std::net::IpAddr>().is_ok() {
        return Ok(());
    }
    let port = url.port_or_known_default().unwrap_or(443);
    let addresses = tokio::net::lookup_host((host, port))
        .await
        .map_err(|err| ToolError::Daemon(err.to_string()))?;
    for address in addresses {
        if action_ip_blocked(address.ip()) {
            return Err(ToolError::InvalidArguments(
                "action URL resolves to a private or loopback address".to_owned(),
            ));
        }
    }
    Ok(())
}

#[derive(Debug)]
struct ParsedScheduleTask {
    name: String,
    prompt: String,
    model: Option<String>,
    schedule: ScheduleSpec,
}

fn parse_schedule_task_args(args: &Value) -> Result<ParsedScheduleTask, ToolError> {
    let name = args
        .get("name")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| ToolError::InvalidArguments("name is required".to_owned()))?;
    if name.chars().count() > 120 {
        return Err(ToolError::InvalidArguments(
            "task name must be at most 120 characters".to_owned(),
        ));
    }
    let prompt = args
        .get("prompt")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| ToolError::InvalidArguments("prompt is required".to_owned()))?;
    if prompt.chars().count() > 8_000 {
        return Err(ToolError::InvalidArguments(
            "task prompt must be at most 8000 characters".to_owned(),
        ));
    }
    let kind_raw = args
        .get("schedule_kind")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| ToolError::InvalidArguments("schedule_kind is required".to_owned()))?;
    let kind = ScheduleKind::from_db(kind_raw).ok_or_else(|| {
        ToolError::InvalidArguments(format!("unknown schedule_kind `{kind_raw}`"))
    })?;
    if kind == ScheduleKind::Webhook {
        return Err(ToolError::InvalidArguments(
            "webhook tasks must be created in Settings and triggered by their webhook URL"
                .to_owned(),
        ));
    }
    let timezone = match args.get("timezone") {
        None | Some(Value::Null) => None,
        Some(Value::String(value)) if !value.trim().is_empty() => Some(value.trim().to_owned()),
        Some(_) => {
            return Err(ToolError::InvalidArguments(
                "timezone must be a non-empty string".to_owned(),
            ));
        }
    };
    if timezone.is_none()
        && matches!(
            kind,
            ScheduleKind::Daily
                | ScheduleKind::Weekdays
                | ScheduleKind::Weekly
                | ScheduleKind::Monthly
        )
    {
        return Err(ToolError::InvalidArguments(
            "timezone is required for calendar schedules".to_owned(),
        ));
    }
    let timezone = timezone.unwrap_or_else(|| "UTC".to_owned());
    schedule::parse_timezone(&timezone).map_err(ToolError::InvalidArguments)?;
    let run_time = match args.get("run_time") {
        None | Some(Value::Null) => None,
        Some(Value::String(value)) if !value.trim().is_empty() => {
            let raw = value.trim();
            Some(
                NaiveTime::parse_from_str(raw, "%H:%M")
                    .or_else(|_| NaiveTime::parse_from_str(raw, "%H:%M:%S"))
                    .map_err(|_| {
                        ToolError::InvalidArguments(
                            "run_time must use HH:MM or HH:MM:SS".to_owned(),
                        )
                    })?,
            )
        }
        Some(_) => {
            return Err(ToolError::InvalidArguments(
                "run_time must use HH:MM or HH:MM:SS".to_owned(),
            ));
        }
    };
    let interval_minutes = match args.get("interval_minutes") {
        None | Some(Value::Null) => None,
        Some(value) => Some(
            value
                .as_i64()
                .and_then(|value| i32::try_from(value).ok())
                .ok_or_else(|| {
                    ToolError::InvalidArguments("interval_minutes must be an integer".to_owned())
                })?,
        ),
    };
    let mut weekdays = match args.get("weekdays") {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::Array(values)) => values
            .iter()
            .map(|value| {
                value
                    .as_u64()
                    .and_then(|value| u8::try_from(value).ok())
                    .filter(|value| (1..=7).contains(value))
                    .ok_or_else(|| {
                        ToolError::InvalidArguments(
                            "weekdays must use ISO values 1 (Monday) through 7 (Sunday)".to_owned(),
                        )
                    })
            })
            .collect::<Result<Vec<_>, _>>()?,
        Some(_) => {
            return Err(ToolError::InvalidArguments(
                "weekdays must be an array".to_owned(),
            ));
        }
    };
    weekdays.sort_unstable();
    weekdays.dedup();
    let day_of_month = match args.get("day_of_month") {
        None | Some(Value::Null) => None,
        Some(value) => Some(
            value
                .as_u64()
                .and_then(|value| u8::try_from(value).ok())
                .ok_or_else(|| {
                    ToolError::InvalidArguments("day_of_month must be an integer".to_owned())
                })?,
        ),
    };
    let run_at = match args.get("run_at") {
        None | Some(Value::Null) => None,
        Some(Value::String(value)) if !value.trim().is_empty() => Some(
            DateTime::parse_from_rfc3339(value.trim())
                .map(|value| value.with_timezone(&Utc))
                .map_err(|_| {
                    ToolError::InvalidArguments(
                        "run_at must be an RFC3339 timestamp with an offset".to_owned(),
                    )
                })?,
        ),
        Some(_) => {
            return Err(ToolError::InvalidArguments(
                "run_at must be an RFC3339 timestamp with an offset".to_owned(),
            ));
        }
    };
    let model = match args.get("model") {
        None | Some(Value::Null) => None,
        Some(Value::String(value)) if !value.trim().is_empty() => Some(value.trim().to_owned()),
        Some(_) => {
            return Err(ToolError::InvalidArguments(
                "model must be a non-empty string".to_owned(),
            ));
        }
    };
    let schedule = ScheduleSpec {
        kind,
        timezone,
        interval_minutes,
        run_time,
        weekdays,
        day_of_month,
        run_at,
    };
    schedule::validate_schedule(&schedule).map_err(ToolError::InvalidArguments)?;
    Ok(ParsedScheduleTask {
        name: name.to_owned(),
        prompt: prompt.to_owned(),
        model,
        schedule,
    })
}

#[derive(Debug, Default)]
struct ParsedTaskPatch {
    name: Option<String>,
    prompt: Option<String>,
    model: Option<Option<String>>,
    schedule_kind: Option<String>,
    interval_minutes: Option<i32>,
    timezone: Option<String>,
    run_time: Option<NaiveTime>,
    weekdays: Option<Vec<u8>>,
    day_of_month: Option<u8>,
    run_at: Option<DateTime<Utc>>,
    enabled: Option<bool>,
}

fn optional_text(args: &Value, key: &str) -> Result<Option<String>, ToolError> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(value)) => {
            let value = value.trim();
            Ok((!value.is_empty()).then(|| value.to_owned()))
        }
        Some(_) => Err(ToolError::InvalidArguments(format!(
            "{key} must be a string"
        ))),
    }
}

fn optional_bool(args: &Value, key: &str) -> Result<Option<bool>, ToolError> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(value) => value
            .as_bool()
            .map(Some)
            .ok_or_else(|| ToolError::InvalidArguments(format!("{key} must be a boolean"))),
    }
}

fn optional_model(args: &Value) -> Result<Option<Option<String>>, ToolError> {
    match args.get("model") {
        None => Ok(None),
        Some(Value::Null) => Ok(Some(None)),
        Some(Value::String(value)) if value.trim().is_empty() => Ok(Some(None)),
        Some(Value::String(value)) => Ok(Some(Some(value.trim().to_owned()))),
        Some(_) => Err(ToolError::InvalidArguments(
            "model must be a string or null".to_owned(),
        )),
    }
}

fn optional_run_time(args: &Value) -> Result<Option<NaiveTime>, ToolError> {
    let Some(raw) = optional_text(args, "run_time")? else {
        return Ok(None);
    };
    NaiveTime::parse_from_str(&raw, "%H:%M")
        .or_else(|_| NaiveTime::parse_from_str(&raw, "%H:%M:%S"))
        .map(Some)
        .map_err(|_| ToolError::InvalidArguments("run_time must use HH:MM or HH:MM:SS".to_owned()))
}

fn optional_interval_minutes(args: &Value) -> Result<Option<i32>, ToolError> {
    match args.get("interval_minutes") {
        None | Some(Value::Null) => Ok(None),
        Some(value) => value
            .as_i64()
            .and_then(|value| i32::try_from(value).ok())
            .map(Some)
            .ok_or_else(|| {
                ToolError::InvalidArguments("interval_minutes must be an integer".to_owned())
            }),
    }
}

fn optional_weekdays(args: &Value) -> Result<Option<Vec<u8>>, ToolError> {
    match args.get("weekdays") {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Array(values)) => {
            let mut days = values
                .iter()
                .map(|value| {
                    value
                        .as_u64()
                        .and_then(|value| u8::try_from(value).ok())
                        .filter(|value| (1..=7).contains(value))
                        .ok_or_else(|| {
                            ToolError::InvalidArguments(
                                "weekdays must use ISO values 1 (Monday) through 7 (Sunday)"
                                    .to_owned(),
                            )
                        })
                })
                .collect::<Result<Vec<_>, _>>()?;
            days.sort_unstable();
            days.dedup();
            Ok(Some(days))
        }
        Some(_) => Err(ToolError::InvalidArguments(
            "weekdays must be an array".to_owned(),
        )),
    }
}

fn optional_day_of_month(args: &Value) -> Result<Option<u8>, ToolError> {
    match args.get("day_of_month") {
        None | Some(Value::Null) => Ok(None),
        Some(value) => value
            .as_u64()
            .and_then(|value| u8::try_from(value).ok())
            .map(Some)
            .ok_or_else(|| {
                ToolError::InvalidArguments("day_of_month must be an integer".to_owned())
            }),
    }
}

fn optional_run_at(args: &Value) -> Result<Option<DateTime<Utc>>, ToolError> {
    let Some(raw) = optional_text(args, "run_at")? else {
        return Ok(None);
    };
    DateTime::parse_from_rfc3339(&raw)
        .map(|value| Some(value.with_timezone(&Utc)))
        .map_err(|_| {
            ToolError::InvalidArguments(
                "run_at must be an RFC3339 timestamp with an offset".to_owned(),
            )
        })
}

fn parse_task_patch(args: &Value) -> Result<ParsedTaskPatch, ToolError> {
    let name = optional_text(args, "name")?;
    if name
        .as_ref()
        .is_some_and(|value| value.chars().count() > 120)
    {
        return Err(ToolError::InvalidArguments(
            "task name must be at most 120 characters".to_owned(),
        ));
    }
    let prompt = optional_text(args, "prompt")?;
    if prompt
        .as_ref()
        .is_some_and(|value| value.chars().count() > 8_000)
    {
        return Err(ToolError::InvalidArguments(
            "task prompt must be at most 8000 characters".to_owned(),
        ));
    }
    let schedule_kind = optional_text(args, "schedule_kind")?;
    if let Some(kind) = schedule_kind.as_deref()
        && ScheduleKind::from_db(kind).is_none()
    {
        return Err(ToolError::InvalidArguments(format!(
            "unknown schedule_kind `{kind}`"
        )));
    }
    if schedule_kind.as_deref() == Some("webhook") {
        return Err(ToolError::InvalidArguments(
            "webhook tasks must be managed in Settings".to_owned(),
        ));
    }
    let timezone = optional_text(args, "timezone")?;
    if let Some(timezone) = timezone.as_deref() {
        schedule::parse_timezone(timezone).map_err(ToolError::InvalidArguments)?;
    }
    let patch = ParsedTaskPatch {
        name,
        prompt,
        model: optional_model(args)?,
        schedule_kind,
        interval_minutes: optional_interval_minutes(args)?,
        timezone,
        run_time: optional_run_time(args)?,
        weekdays: optional_weekdays(args)?,
        day_of_month: optional_day_of_month(args)?,
        run_at: optional_run_at(args)?,
        enabled: optional_bool(args, "enabled")?,
    };
    if patch.name.is_none()
        && patch.prompt.is_none()
        && patch.model.is_none()
        && patch.schedule_kind.is_none()
        && patch.interval_minutes.is_none()
        && patch.timezone.is_none()
        && patch.run_time.is_none()
        && patch.weekdays.is_none()
        && patch.day_of_month.is_none()
        && patch.run_at.is_none()
        && patch.enabled.is_none()
    {
        return Err(ToolError::InvalidArguments(
            "at least one task field must be supplied".to_owned(),
        ));
    }
    Ok(patch)
}

fn scheduled_task_json(row: &ScheduledTaskRow) -> Value {
    json!({
        "id": row.id,
        "name": row.name,
        "prompt": row.prompt,
        "model": row.model,
        "project_id": row.project_id,
        "schedule_kind": row.schedule_kind,
        "timezone": row.timezone,
        "interval_minutes": row.interval_minutes,
        "run_time": row.run_time.map(|value| value.format("%H:%M").to_string()),
        "weekdays": row
            .weekdays
            .iter()
            .filter_map(|day| u8::try_from(*day).ok())
            .collect::<Vec<_>>(),
        "day_of_month": row.day_of_month.and_then(|day| u8::try_from(day).ok()),
        "run_at": row.run_at,
        "enabled": row.enabled,
        "next_run_at": row.next_run_at,
        "last_run_at": row.last_run_at,
        "last_run_id": row.last_run_id
    })
}

impl ChatTitleTool {
    fn new(store: Store) -> Self {
        Self { store }
    }
}

#[async_trait]
impl Tool for ChatTitleTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "set_chat_title".to_owned(),
            description: "Set a concise title for a new conversation; existing user titles are never overwritten".to_owned(),
            schema: json!({
                "type": "object",
                "properties": {
                    "title": {
                        "type": "string",
                        "description": "A concise 3-6 word title in the user's language",
                        "minLength": 1,
                        "maxLength": 80
                    }
                },
                "required": ["title"]
            }),
        }
    }

    fn approval(&self) -> ApprovalPolicy {
        ApprovalPolicy::Auto
    }

    async fn execute(&self, ctx: &ToolContext, args: Value) -> Result<ToolOutput, ToolError> {
        let title = args
            .get("title")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .ok_or_else(|| ToolError::InvalidArguments("title is required".to_owned()))?;
        if title.chars().count() > 80 {
            return Err(ToolError::InvalidArguments(
                "conversation title must be at most 80 characters".to_owned(),
            ));
        }
        let mut tx = self
            .store
            .begin_tenant(ctx.tenant_id)
            .await
            .map_err(|err| ToolError::Daemon(err.to_string()))?;
        let (updated, effective_title) =
            match sessions::set_title_if_empty(&mut tx, ctx.session_id, title)
                .await
                .map_err(|err| ToolError::Daemon(err.to_string()))?
            {
                Some(row) => (true, row.title),
                None => {
                    let row = sessions::get(&mut tx, ctx.session_id)
                        .await
                        .map_err(|err| ToolError::Daemon(err.to_string()))?;
                    (false, row.title)
                }
            };
        tx.commit()
            .await
            .map_err(|err| ToolError::Daemon(err.to_string()))?;
        Ok(ToolOutput {
            content: json!({
                "updated": updated,
                "title": effective_title
            })
            .to_string(),
            is_error: false,
            image_urls: Vec::new(),
            video_urls: Vec::new(),
            file_outputs: Vec::new(),
        })
    }
}

impl ScheduleTaskTool {
    fn new(store: Store) -> Self {
        Self { store }
    }
}

#[async_trait]
impl Tool for ScheduleTaskTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "schedule_task".to_owned(),
            description: "Create a recurring or one-time scheduled task only when the user explicitly asks to schedule it. Ask a concise clarification question first when the requested timing or timezone is ambiguous.".to_owned(),
            schema: json!({
                "type": "object",
                "properties": {
                    "name": {
                        "type": "string",
                        "description": "A concise task name",
                        "minLength": 1,
                        "maxLength": 120
                    },
                    "prompt": {
                        "type": "string",
                        "description": "The complete prompt to send each time the task runs",
                        "minLength": 1,
                        "maxLength": 8000
                    },
                    "schedule_kind": {
                        "type": "string",
                        "enum": ["once", "interval", "daily", "weekdays", "weekly", "monthly"]
                    },
                    "timezone": {
                        "type": "string",
                        "description": "IANA timezone such as Asia/Shanghai. Required for daily, weekdays, weekly and monthly schedules."
                    },
                    "interval_minutes": {
                        "type": "integer",
                        "minimum": 5,
                        "maximum": 525600
                    },
                    "run_time": {
                        "type": "string",
                        "description": "Local wall-clock time in HH:MM for calendar schedules"
                    },
                    "weekdays": {
                        "type": "array",
                        "items": {"type": "integer", "minimum": 1, "maximum": 7},
                        "description": "ISO weekdays for weekly schedules: 1=Monday through 7=Sunday"
                    },
                    "day_of_month": {
                        "type": "integer",
                        "minimum": 1,
                        "maximum": 31
                    },
                    "run_at": {
                        "type": "string",
                        "description": "RFC3339 timestamp with an offset for one-time schedules"
                    },
                    "model": {
                        "type": "string",
                        "description": "Optional model override; omit to inherit the project or deployment default"
                    }
                },
                "required": ["name", "prompt", "schedule_kind"]
            }),
        }
    }

    fn approval(&self) -> ApprovalPolicy {
        ApprovalPolicy::Ask
    }

    async fn execute(&self, ctx: &ToolContext, args: Value) -> Result<ToolOutput, ToolError> {
        let parsed = parse_schedule_task_args(&args)?;
        let user_id = ctx.user_id.ok_or_else(|| {
            ToolError::InvalidArguments("schedule_task requires an authenticated user".to_owned())
        })?;
        let mut tx = self
            .store
            .begin_tenant(ctx.tenant_id)
            .await
            .map_err(|err| ToolError::Daemon(err.to_string()))?;
        let session = sessions::get(&mut tx, ctx.session_id)
            .await
            .map_err(|err| ToolError::Daemon(err.to_string()))?;
        if session.space_id != ctx.space_id {
            return Err(ToolError::InvalidArguments(
                "the current session does not belong to this space".to_owned(),
            ));
        }
        let row = tasks::create(
            &mut tx,
            tasks::NewTask {
                space_id: ctx.space_id,
                project_id: session.project_id,
                session_id: None,
                agent_id: None,
                user_id: Some(user_id),
                name: &parsed.name,
                prompt: &parsed.prompt,
                model: parsed.model.as_deref(),
                schedule: parsed.schedule,
                source_kind: "task",
                enabled: true,
            },
        )
        .await
        .map_err(|err| {
            if err.is_conflict() {
                ToolError::InvalidArguments(err.to_string())
            } else {
                ToolError::Daemon(err.to_string())
            }
        })?;
        tx.commit()
            .await
            .map_err(|err| ToolError::Daemon(err.to_string()))?;
        Ok(ToolOutput {
            content: scheduled_task_json(&row).to_string(),
            is_error: false,
            image_urls: Vec::new(),
            video_urls: Vec::new(),
            file_outputs: Vec::new(),
        })
    }
}

impl ListTasksTool {
    fn new(store: Store) -> Self {
        Self { store }
    }
}

#[async_trait]
impl Tool for ListTasksTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "list_tasks".to_owned(),
            description: "List scheduled tasks owned by the current user in this space. Use this before changing, pausing, resuming, running or deleting a task.".to_owned(),
            schema: json!({
                "type": "object",
                "properties": {}
            }),
        }
    }

    fn approval(&self) -> ApprovalPolicy {
        ApprovalPolicy::Auto
    }

    async fn execute(&self, ctx: &ToolContext, _args: Value) -> Result<ToolOutput, ToolError> {
        let user_id = ctx.user_id.ok_or_else(|| {
            ToolError::InvalidArguments("list_tasks requires an authenticated user".to_owned())
        })?;
        let mut tx = self
            .store
            .begin_tenant(ctx.tenant_id)
            .await
            .map_err(|err| ToolError::Daemon(err.to_string()))?;
        let rows = tasks::list(&mut tx, ctx.space_id)
            .await
            .map_err(|err| ToolError::Daemon(err.to_string()))?;
        tx.commit()
            .await
            .map_err(|err| ToolError::Daemon(err.to_string()))?;
        let owned = rows
            .iter()
            .filter(|row| row.user_id == Some(user_id))
            .map(scheduled_task_json)
            .collect::<Vec<_>>();
        Ok(ToolOutput {
            content: json!({ "tasks": owned }).to_string(),
            is_error: false,
            image_urls: Vec::new(),
            video_urls: Vec::new(),
            file_outputs: Vec::new(),
        })
    }
}

impl ManageTaskTool {
    fn new(store: Store) -> Self {
        Self { store }
    }
}

#[async_trait]
impl Tool for ManageTaskTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "manage_task".to_owned(),
            description: "Update, pause, resume, run now, or delete one scheduled task owned by the current user. Use list_tasks first to obtain task_id. Only use this after an explicit user request.".to_owned(),
            schema: json!({
                "type": "object",
                "properties": {
                    "task_id": {
                        "type": "string",
                        "description": "Task UUID returned by schedule_task or list_tasks"
                    },
                    "action": {
                        "type": "string",
                        "enum": ["update", "pause", "resume", "run_now", "delete"]
                    },
                    "name": {"type": "string", "maxLength": 120},
                    "prompt": {"type": "string", "maxLength": 8000},
                    "model": {
                        "type": ["string", "null"],
                        "description": "Model override; null or an empty string clears it"
                    },
                    "schedule_kind": {
                        "type": "string",
                        "enum": ["once", "interval", "daily", "weekdays", "weekly", "monthly"]
                    },
                    "timezone": {"type": "string"},
                    "interval_minutes": {
                        "type": "integer",
                        "minimum": 5,
                        "maximum": 525600
                    },
                    "run_time": {"type": "string"},
                    "weekdays": {
                        "type": "array",
                        "items": {"type": "integer", "minimum": 1, "maximum": 7}
                    },
                    "day_of_month": {
                        "type": "integer",
                        "minimum": 1,
                        "maximum": 31
                    },
                    "run_at": {"type": "string"},
                    "enabled": {"type": "boolean"}
                },
                "required": ["task_id", "action"]
            }),
        }
    }

    fn approval(&self) -> ApprovalPolicy {
        ApprovalPolicy::Ask
    }

    async fn execute(&self, ctx: &ToolContext, args: Value) -> Result<ToolOutput, ToolError> {
        let user_id = ctx.user_id.ok_or_else(|| {
            ToolError::InvalidArguments("manage_task requires an authenticated user".to_owned())
        })?;
        let task_id = args
            .get("task_id")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .ok_or_else(|| ToolError::InvalidArguments("task_id is required".to_owned()))
            .and_then(|value| {
                uuid::Uuid::parse_str(value)
                    .map_err(|_| ToolError::InvalidArguments("task_id must be a UUID".to_owned()))
            })?;
        let action = args
            .get("action")
            .and_then(Value::as_str)
            .map(|value| value.trim().to_ascii_lowercase())
            .filter(|value| !value.is_empty())
            .ok_or_else(|| ToolError::InvalidArguments("action is required".to_owned()))?;
        let mut tx = self
            .store
            .begin_tenant(ctx.tenant_id)
            .await
            .map_err(|err| ToolError::Daemon(err.to_string()))?;
        let current = tasks::get(&mut tx, task_id).await.map_err(|err| {
            if err.is_not_found() {
                ToolError::InvalidArguments("scheduled task not found".to_owned())
            } else {
                ToolError::Daemon(err.to_string())
            }
        })?;
        if current.space_id != ctx.space_id || current.user_id != Some(user_id) {
            return Err(ToolError::InvalidArguments(
                "scheduled task not found for the current user".to_owned(),
            ));
        }
        if action == "delete" {
            tasks::delete(&mut tx, task_id)
                .await
                .map_err(|err| ToolError::Daemon(err.to_string()))?;
            tx.commit()
                .await
                .map_err(|err| ToolError::Daemon(err.to_string()))?;
            return Ok(ToolOutput {
                content: json!({
                    "action": "delete",
                    "deleted": true,
                    "task_id": task_id
                })
                .to_string(),
                is_error: false,
                image_urls: Vec::new(),
                video_urls: Vec::new(),
                file_outputs: Vec::new(),
            });
        }
        let row = match action.as_str() {
            "pause" | "resume" => tasks::update(
                &mut tx,
                task_id,
                tasks::TaskPatch {
                    enabled: Some(action == "resume"),
                    ..tasks::TaskPatch::default()
                },
            )
            .await
            .map_err(task_mutation_error)?,
            "run_now" => tasks::trigger_now(&mut tx, task_id)
                .await
                .map_err(task_mutation_error)?,
            "update" => {
                let patch = parse_task_patch(&args)?;
                tasks::update(
                    &mut tx,
                    task_id,
                    tasks::TaskPatch {
                        name: patch.name.as_deref(),
                        prompt: patch.prompt.as_deref(),
                        model: patch.model.as_ref().map(|value| value.as_deref()),
                        agent_id: None,
                        schedule_kind: patch.schedule_kind.as_deref(),
                        interval_minutes: patch.interval_minutes,
                        timezone: patch.timezone.as_deref(),
                        run_time: patch.run_time,
                        weekdays: patch.weekdays.as_deref(),
                        day_of_month: patch.day_of_month,
                        run_at: patch.run_at,
                        enabled: patch.enabled,
                    },
                )
                .await
                .map_err(task_mutation_error)?
            }
            _ => {
                return Err(ToolError::InvalidArguments(
                    "action must be update, pause, resume, run_now or delete".to_owned(),
                ));
            }
        };
        tx.commit()
            .await
            .map_err(|err| ToolError::Daemon(err.to_string()))?;
        Ok(ToolOutput {
            content: json!({
                "action": action,
                "task": scheduled_task_json(&row)
            })
            .to_string(),
            is_error: false,
            image_urls: Vec::new(),
            video_urls: Vec::new(),
            file_outputs: Vec::new(),
        })
    }
}

fn task_mutation_error(err: lanting_store::StoreError) -> ToolError {
    if err.is_conflict() || err.is_not_found() {
        ToolError::InvalidArguments(err.to_string())
    } else {
        ToolError::Daemon(err.to_string())
    }
}

async fn workspace_embedding(
    resolver: Option<&Arc<ModelResolver>>,
    ctx: &ToolContext,
    text: &str,
) -> Option<Vec<f32>> {
    let resolved = resolver?
        .resolve_role(
            ctx.tenant_id,
            ctx.space_id,
            ctx.user_id,
            ModelRole::Embedding,
        )
        .await
        .ok()?;
    let mut vectors = resolved
        .provider
        .embed(EmbedRequest {
            model: resolved.reference.model().to_owned(),
            input: vec![text.to_owned()],
        })
        .await
        .ok()?;
    vectors
        .drain(..)
        .next()
        .filter(|vector| vector.len() == SCHEMA_EMBEDDING_DIM)
}

impl SaveMemoryTool {
    fn new(store: Store, embedder: Option<Arc<ModelResolver>>) -> Self {
        Self { store, embedder }
    }
}

#[async_trait]
impl Tool for SaveMemoryTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "save_memory".to_owned(),
            description: "Save a durable user preference or reusable fact to private long-term memory for future conversations".to_owned(),
            schema: json!({
                "type": "object",
                "properties": {
                    "content": {
                        "type": "string",
                        "description": "A concise, standalone memory. Never include passwords, API keys, authentication secrets, or financial account numbers.",
                        "minLength": 1,
                        "maxLength": 1000
                    }
                },
                "required": ["content"]
            }),
        }
    }

    fn approval(&self) -> ApprovalPolicy {
        ApprovalPolicy::Auto
    }

    async fn execute(&self, ctx: &ToolContext, args: Value) -> Result<ToolOutput, ToolError> {
        let user_id = ctx.user_id.ok_or_else(|| {
            ToolError::InvalidArguments("save_memory requires an authenticated user".to_owned())
        })?;
        let content = args
            .get("content")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .ok_or_else(|| ToolError::InvalidArguments("content is required".to_owned()))?;
        if content.chars().count() > 1000 {
            return Err(ToolError::InvalidArguments(
                "memory content must be at most 1000 characters".to_owned(),
            ));
        }
        let embedding = workspace_embedding(self.embedder.as_ref(), ctx, content).await;
        let mut tx = self
            .store
            .begin_tenant(ctx.tenant_id)
            .await
            .map_err(|err| ToolError::Daemon(err.to_string()))?;
        let row = memories::create_extracted(
            &mut tx,
            ctx.space_id,
            Some(user_id),
            Some(ctx.session_id),
            None,
            content,
            embedding.as_deref(),
        )
        .await
        .map_err(|err| ToolError::Daemon(err.to_string()))?;
        tx.commit()
            .await
            .map_err(|err| ToolError::Daemon(err.to_string()))?;
        Ok(ToolOutput {
            content: json!({
                "saved": row.is_some(),
                "duplicate": row.is_none(),
                "content": content
            })
            .to_string(),
            is_error: false,
            image_urls: Vec::new(),
            video_urls: Vec::new(),
            file_outputs: Vec::new(),
        })
    }
}

impl KnowledgeSearchTool {
    fn new(store: Store, embedder: Option<Arc<ModelResolver>>) -> Self {
        Self { store, embedder }
    }
}

#[async_trait]
impl Tool for KnowledgeSearchTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "search_knowledge".to_owned(),
            description: "Search the space knowledge base and return citations with doc_id, chunk_id and page".to_owned(),
            schema: json!({
                "type": "object",
                "properties": {
                    "query": {"type": "string"},
                    "collection_id": {"type": "string"},
                    "project_id": {
                        "type": "string",
                        "description": "Optional project id; omit to use the conversation's project, pass an empty string to search the whole space"
                    },
                    "top_k": {"type": "integer", "minimum": 1, "maximum": 50}
                },
                "required": ["query"]
            }),
        }
    }

    fn approval(&self) -> ApprovalPolicy {
        ApprovalPolicy::Auto
    }

    async fn execute(&self, ctx: &ToolContext, args: Value) -> Result<ToolOutput, ToolError> {
        let query = args
            .get("query")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .ok_or_else(|| ToolError::InvalidArguments("query is required".to_owned()))?;
        let collection_id = match args.get("collection_id") {
            None | Some(Value::Null) => None,
            Some(Value::String(raw)) if raw.trim().is_empty() => None,
            Some(Value::String(raw)) => Some(raw.parse::<CollectionId>().map_err(|_| {
                ToolError::InvalidArguments(
                    "collection_id must be a valid collection identifier".to_owned(),
                )
            })?),
            Some(_) => {
                return Err(ToolError::InvalidArguments(
                    "collection_id must be a string".to_owned(),
                ));
            }
        };
        let mut lookup = self
            .store
            .begin_tenant(ctx.tenant_id)
            .await
            .map_err(|err| ToolError::Daemon(err.to_string()))?;
        let session_project = sessions::get(&mut lookup, ctx.session_id)
            .await
            .ok()
            .and_then(|session| session.project_id);
        let run = runs::get(&mut lookup, ctx.run_id).await.ok();
        let run_collections = run
            .as_ref()
            .map(|run| knowledge_collections_from_budget(&run.budget))
            .unwrap_or_default();
        let agent_collections = match run.as_ref().and_then(|run| run.agent_id) {
            Some(agent_id) => agents::get(&mut lookup, agent_id)
                .await
                .map(|agent| {
                    let mut collections = Vec::new();
                    for collection_id in agent.knowledge_collection_ids {
                        let collection_id = CollectionId::new(collection_id);
                        if !collections.contains(&collection_id) {
                            collections.push(collection_id);
                        }
                    }
                    collections
                })
                .unwrap_or_default(),
            None => Vec::new(),
        };
        let knowledge_collections = if run_collections.is_empty() {
            agent_collections
        } else {
            run_collections
        };
        let _ = lookup.commit().await;
        let project_id = match args.get("project_id") {
            Some(Value::String(raw)) if raw.trim().is_empty() => None,
            Some(Value::String(raw)) => raw.parse().ok(),
            _ => session_project,
        };
        if let Some(requested) = collection_id
            && !knowledge_collections.is_empty()
            && !knowledge_collections.contains(&requested)
        {
            return Err(ToolError::InvalidArguments(
                "collection_id is not attached to this run's knowledge collection scope".to_owned(),
            ));
        }
        let top_k = args
            .get("top_k")
            .and_then(Value::as_i64)
            .unwrap_or(lanting_knowledge::DEFAULT_TOP_K)
            .clamp(1, lanting_knowledge::MAX_TOP_K);

        let embedding = workspace_embedding(self.embedder.as_ref(), ctx, query).await;

        let mut tx = self
            .store
            .begin_tenant(ctx.tenant_id)
            .await
            .map_err(|err| ToolError::Daemon(err.to_string()))?;
        let hits = if !knowledge_collections.is_empty() {
            let targets = collection_id
                .map(|id| vec![id])
                .unwrap_or_else(|| knowledge_collections.clone());
            let mut hits = Vec::new();
            for collection in targets {
                hits.extend(
                    hybrid_search(
                        &mut tx,
                        ctx.space_id,
                        query,
                        embedding.as_deref(),
                        Some(collection),
                        None,
                        top_k,
                    )
                    .await
                    .map_err(|err| ToolError::Daemon(err.to_string()))?,
                );
            }
            hits.sort_by(|left, right| {
                right
                    .score
                    .total_cmp(&left.score)
                    .then_with(|| left.chunk_id.cmp(&right.chunk_id))
            });
            hits.truncate(top_k as usize);
            hits
        } else {
            hybrid_search(
                &mut tx,
                ctx.space_id,
                query,
                embedding.as_deref(),
                collection_id,
                project_id,
                top_k,
            )
            .await
            .map_err(|err| ToolError::Daemon(err.to_string()))?
        };
        tx.commit()
            .await
            .map_err(|err| ToolError::Daemon(err.to_string()))?;

        let citations: Vec<Value> = hits
            .into_iter()
            .map(|hit| {
                json!({
                    "doc_id": hit.document_id,
                    "document_name": hit.document_name,
                    "chunk_id": hit.chunk_id,
                    "page": hit.page,
                    "char_offset": hit.char_offset,
                    "content": hit.content,
                    "score": hit.score
                })
            })
            .collect();
        Ok(ToolOutput {
            content: serde_json::to_string(&citations)
                .map_err(|err| ToolError::Daemon(err.to_string()))?,
            is_error: false,
            image_urls: Vec::new(),
            video_urls: Vec::new(),
            file_outputs: Vec::new(),
        })
    }
}

struct SavePlanDraftTool {
    store: Store,
}

impl SavePlanDraftTool {
    fn new(store: Store) -> Self {
        Self { store }
    }
}

fn required_text(args: &Value, name: &str) -> Result<String, ToolError> {
    args.get(name)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
        .ok_or_else(|| ToolError::InvalidArguments(format!("{name} is required")))
}

fn string_list(value: Option<&Value>, field: &str) -> Result<Vec<String>, ToolError> {
    let Some(value) = value else {
        return Ok(Vec::new());
    };
    let values = value
        .as_array()
        .ok_or_else(|| ToolError::InvalidArguments(format!("{field} must be an array")))?;
    values
        .iter()
        .map(|item| {
            item.as_str()
                .map(str::trim)
                .filter(|text| !text.is_empty())
                .map(str::to_owned)
                .ok_or_else(|| {
                    ToolError::InvalidArguments(format!("{field} must contain non-empty strings"))
                })
        })
        .collect()
}

fn parse_plan_steps(args: &Value) -> Result<Vec<plans::PlanStepInput>, ToolError> {
    let steps = args
        .get("steps")
        .and_then(Value::as_array)
        .ok_or_else(|| ToolError::InvalidArguments("steps must be an array".to_owned()))?;
    steps
        .iter()
        .map(|step| {
            Ok(plans::PlanStepInput {
                title: required_text(step, "title")?,
                detail: step
                    .get("detail")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .trim()
                    .to_owned(),
                completion_criteria: step
                    .get("completion_criteria")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .trim()
                    .to_owned(),
                checkpoint: step
                    .get("checkpoint")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
            })
        })
        .collect()
}

fn parse_goal_steps(args: &Value) -> Result<Vec<goals::GoalStepInput>, ToolError> {
    let steps = args
        .get("steps")
        .and_then(Value::as_array)
        .ok_or_else(|| ToolError::InvalidArguments("steps must be an array".to_owned()))?;
    steps
        .iter()
        .map(|step| {
            Ok(goals::GoalStepInput {
                title: required_text(step, "title")?,
                detail: step
                    .get("detail")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .trim()
                    .to_owned(),
                completion_criteria: step
                    .get("completion_criteria")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .trim()
                    .to_owned(),
                checkpoint: step
                    .get("checkpoint")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
            })
        })
        .collect()
}

fn plan_step_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "title": {"type": "string"},
            "detail": {"type": "string"},
            "completion_criteria": {"type": "string"},
            "checkpoint": {"type": "boolean"}
        },
        "required": ["title", "detail", "completion_criteria"]
    })
}

#[async_trait]
impl Tool for SavePlanDraftTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "save_plan_draft".to_owned(),
            description: "Save or replace the editable plan shown to the user in plan mode. This never executes the plan.".to_owned(),
            schema: json!({
                "type": "object",
                "properties": {
                    "title": {"type": "string"},
                    "objective": {"type": "string"},
                    "assumptions": {"type": "array", "items": {"type": "string"}},
                    "steps": {
                        "type": "array",
                        "items": plan_step_schema(),
                        "minItems": 1,
                        "maxItems": 40
                    }
                },
                "required": ["title", "objective", "steps"]
            }),
        }
    }

    fn approval(&self) -> ApprovalPolicy {
        ApprovalPolicy::Auto
    }

    async fn execute(&self, ctx: &ToolContext, args: Value) -> Result<ToolOutput, ToolError> {
        let mut tx = self
            .store
            .begin_tenant(ctx.tenant_id)
            .await
            .map_err(|err| ToolError::Daemon(err.to_string()))?;
        let run = runs::get(&mut tx, ctx.run_id)
            .await
            .map_err(|err| ToolError::Daemon(err.to_string()))?;
        if run.budget.get("mode").and_then(Value::as_str) != Some("plan") {
            return Err(ToolError::InvalidArguments(
                "save_plan_draft is only available in plan mode".to_owned(),
            ));
        }
        let input = plans::PlanInput {
            title: required_text(&args, "title")?,
            objective: args
                .get("objective")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .trim()
                .to_owned(),
            assumptions: string_list(args.get("assumptions"), "assumptions")?,
            steps: parse_plan_steps(&args)?,
        };
        let (plan, steps) = plans::save_for_run(&mut tx, ctx.run_id, &input)
            .await
            .map_err(|err| ToolError::Daemon(err.to_string()))?;
        tx.commit()
            .await
            .map_err(|err| ToolError::Daemon(err.to_string()))?;
        Ok(ToolOutput {
            content: json!({
                "plan_id": plan.id,
                "version": plan.version,
                "step_count": steps.len(),
                "status": "draft"
            })
            .to_string(),
            is_error: false,
            image_urls: Vec::new(),
            video_urls: Vec::new(),
            file_outputs: Vec::new(),
        })
    }
}

struct ProposeGoalTool {
    store: Store,
}

impl ProposeGoalTool {
    fn new(store: Store) -> Self {
        Self { store }
    }
}

#[async_trait]
impl Tool for ProposeGoalTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "propose_goal".to_owned(),
            description: "Create or replace the proposed goal and ordered steps shown to the user in goal mode. The user must confirm before it starts.".to_owned(),
            schema: json!({
                "type": "object",
                "properties": {
                    "title": {"type": "string"},
                    "objective": {"type": "string"},
                    "completion_criteria": {"type": "string"},
                    "steps": {
                        "type": "array",
                        "items": plan_step_schema(),
                        "minItems": 1,
                        "maxItems": 40
                    }
                },
                "required": ["title", "objective", "completion_criteria", "steps"]
            }),
        }
    }

    fn approval(&self) -> ApprovalPolicy {
        ApprovalPolicy::Auto
    }

    async fn execute(&self, ctx: &ToolContext, args: Value) -> Result<ToolOutput, ToolError> {
        let mut tx = self
            .store
            .begin_tenant(ctx.tenant_id)
            .await
            .map_err(|err| ToolError::Daemon(err.to_string()))?;
        let run = runs::get(&mut tx, ctx.run_id)
            .await
            .map_err(|err| ToolError::Daemon(err.to_string()))?;
        if run.budget.get("mode").and_then(Value::as_str) != Some("goal") || run.goal_id.is_some() {
            return Err(ToolError::InvalidArguments(
                "propose_goal is only available before a goal-mode run is bound to a goal"
                    .to_owned(),
            ));
        }
        let input = goals::GoalInput {
            title: required_text(&args, "title")?,
            objective: args
                .get("objective")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .trim()
                .to_owned(),
            completion_criteria: args
                .get("completion_criteria")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .trim()
                .to_owned(),
            steps: parse_goal_steps(&args)?,
        };
        let (goal, steps) = goals::propose_for_run(&mut tx, ctx.run_id, &input)
            .await
            .map_err(|err| ToolError::Daemon(err.to_string()))?;
        tx.commit()
            .await
            .map_err(|err| ToolError::Daemon(err.to_string()))?;
        Ok(ToolOutput {
            content: json!({
                "goal_id": goal.id,
                "status": "proposed",
                "step_count": steps.len()
            })
            .to_string(),
            is_error: false,
            image_urls: Vec::new(),
            video_urls: Vec::new(),
            file_outputs: Vec::new(),
        })
    }
}

struct ReportGoalProgressTool {
    store: Store,
}

impl ReportGoalProgressTool {
    fn new(store: Store) -> Self {
        Self { store }
    }
}

#[async_trait]
impl Tool for ReportGoalProgressTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "report_goal_progress".to_owned(),
            description: "Report the outcome of the current goal step. The backend advances to the next step only after this run finishes and only when no checkpoint is set.".to_owned(),
            schema: json!({
                "type": "object",
                "properties": {
                    "goal_step_id": {"type": "string"},
                    "status": {"enum": ["completed", "blocked"]},
                    "summary": {"type": "string"},
                    "evidence": {"type": "array", "items": {"type": "string"}}
                },
                "required": ["status", "summary"]
            }),
        }
    }

    fn approval(&self) -> ApprovalPolicy {
        ApprovalPolicy::Auto
    }

    async fn execute(&self, ctx: &ToolContext, args: Value) -> Result<ToolOutput, ToolError> {
        let mut tx = self
            .store
            .begin_tenant(ctx.tenant_id)
            .await
            .map_err(|err| ToolError::Daemon(err.to_string()))?;
        let run = runs::get(&mut tx, ctx.run_id)
            .await
            .map_err(|err| ToolError::Daemon(err.to_string()))?;
        if run.budget.get("mode").and_then(Value::as_str) != Some("goal") || run.goal_id.is_none() {
            return Err(ToolError::InvalidArguments(
                "report_goal_progress requires an active goal-bound run".to_owned(),
            ));
        }
        let step_id =
            match args.get("goal_step_id").and_then(Value::as_str) {
                Some(raw) => Some(raw.parse::<uuid::Uuid>().map_err(|_| {
                    ToolError::InvalidArguments("goal_step_id is invalid".to_owned())
                })?),
                None => None,
            };
        let status = required_text(&args, "status")?;
        let summary = required_text(&args, "summary")?;
        let evidence = string_list(args.get("evidence"), "evidence")?;
        let (goal, step) =
            goals::apply_progress(&mut tx, ctx.run_id, step_id, &status, &summary, &evidence)
                .await
                .map_err(|err| ToolError::Daemon(err.to_string()))?;
        tx.commit()
            .await
            .map_err(|err| ToolError::Daemon(err.to_string()))?;
        Ok(ToolOutput {
            content: json!({
                "goal_id": goal.id,
                "goal_status": goal.status,
                "step_id": step.id,
                "step_status": step.status
            })
            .to_string(),
            is_error: false,
            image_urls: Vec::new(),
            video_urls: Vec::new(),
            file_outputs: Vec::new(),
        })
    }
}

struct TeamTool {
    store: Store,
    handoff: bool,
}

struct ArtifactTool {
    store: Store,
}

impl ArtifactTool {
    fn new(store: Store) -> Self {
        Self { store }
    }
}

#[async_trait]
impl Tool for ArtifactTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "artifact".to_owned(),
            description:
                "Create, read or update a persistent editable canvas artifact for this conversation"
                    .to_owned(),
            schema: json!({
                "type": "object",
                "properties": {
                    "action": {"enum": ["create", "update", "get"]},
                    "id": {"type": "string"},
                    "title": {"type": "string"},
                    "kind": {"enum": ["document", "code", "presentation"]},
                    "language": {"type": "string"},
                    "content": {"type": "string"}
                },
                "required": ["action"]
            }),
        }
    }

    fn approval(&self) -> ApprovalPolicy {
        ApprovalPolicy::Auto
    }

    async fn execute(&self, ctx: &ToolContext, args: Value) -> Result<ToolOutput, ToolError> {
        let action = args
            .get("action")
            .and_then(Value::as_str)
            .ok_or_else(|| ToolError::InvalidArguments("action is required".to_owned()))?;
        let mut tx = self
            .store
            .begin_tenant(ctx.tenant_id)
            .await
            .map_err(|err| ToolError::Daemon(err.to_string()))?;
        let output = match action {
            "create" => {
                let title = args
                    .get("title")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|value| !value.is_empty())
                    .ok_or_else(|| ToolError::InvalidArguments("title is required".to_owned()))?;
                let content = args
                    .get("content")
                    .and_then(Value::as_str)
                    .ok_or_else(|| ToolError::InvalidArguments("content is required".to_owned()))?;
                let kind = args
                    .get("kind")
                    .and_then(Value::as_str)
                    .unwrap_or("document");
                if !matches!(kind, "document" | "code" | "presentation") {
                    return Err(ToolError::InvalidArguments(
                        "kind must be document, code or presentation".to_owned(),
                    ));
                }
                let language = args.get("language").and_then(Value::as_str).unwrap_or("");
                let row = artifacts::create(
                    &mut tx,
                    artifacts::NewArtifact {
                        space_id: ctx.space_id,
                        session_id: ctx.session_id,
                        run_id: Some(ctx.run_id),
                        message_id: None,
                        user_id: None,
                        title,
                        kind,
                        language,
                        content,
                    },
                )
                .await
                .map_err(|err| ToolError::Daemon(err.to_string()))?;
                json!({
                    "id": row.id,
                    "title": row.title,
                    "kind": row.kind,
                    "language": row.language,
                    "version": row.version
                })
            }
            "update" => {
                let id = args
                    .get("id")
                    .and_then(Value::as_str)
                    .ok_or_else(|| ToolError::InvalidArguments("id is required".to_owned()))?
                    .parse::<uuid::Uuid>()
                    .map_err(|err| ToolError::InvalidArguments(err.to_string()))?;
                let existing = artifacts::get(&mut tx, id)
                    .await
                    .map_err(|err| ToolError::Daemon(err.to_string()))?;
                if existing.space_id != ctx.space_id || existing.session_id != ctx.session_id {
                    return Err(ToolError::InvalidArguments(
                        "artifact belongs to another conversation".to_owned(),
                    ));
                }
                let row = artifacts::update(
                    &mut tx,
                    ctx.space_id,
                    id,
                    artifacts::ArtifactPatch {
                        title: args.get("title").and_then(Value::as_str),
                        language: args.get("language").and_then(Value::as_str),
                        content: args.get("content").and_then(Value::as_str),
                        user_id: None,
                    },
                )
                .await
                .map_err(|err| ToolError::Daemon(err.to_string()))?;
                json!({
                    "id": row.id,
                    "title": row.title,
                    "kind": row.kind,
                    "language": row.language,
                    "version": row.version
                })
            }
            "get" => {
                let id = args
                    .get("id")
                    .and_then(Value::as_str)
                    .ok_or_else(|| ToolError::InvalidArguments("id is required".to_owned()))?
                    .parse::<uuid::Uuid>()
                    .map_err(|err| ToolError::InvalidArguments(err.to_string()))?;
                let existing = artifacts::get(&mut tx, id)
                    .await
                    .map_err(|err| ToolError::Daemon(err.to_string()))?;
                if existing.space_id != ctx.space_id || existing.session_id != ctx.session_id {
                    return Err(ToolError::InvalidArguments(
                        "artifact belongs to another conversation".to_owned(),
                    ));
                }
                json!({
                    "id": existing.id,
                    "title": existing.title,
                    "kind": existing.kind,
                    "language": existing.language,
                    "content": existing.content,
                    "version": existing.version
                })
            }
            other => {
                return Err(ToolError::InvalidArguments(format!(
                    "unsupported artifact action {other}"
                )));
            }
        };
        tx.commit()
            .await
            .map_err(|err| ToolError::Daemon(err.to_string()))?;
        Ok(ToolOutput {
            content: output.to_string(),
            is_error: false,
            image_urls: Vec::new(),
            video_urls: Vec::new(),
            file_outputs: Vec::new(),
        })
    }
}

impl TeamTool {
    fn new(store: Store, handoff: bool) -> Self {
        Self { store, handoff }
    }
}

#[async_trait]
impl Tool for TeamTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: if self.handoff {
                "handoff".to_owned()
            } else {
                "spawn_agent".to_owned()
            },
            description: if self.handoff {
                "Hand off the current task to a configured agent as a child run".to_owned()
            } else {
                "Spawn a configured agent as a child run".to_owned()
            },
            schema: json!({
                "type": "object",
                "properties": {
                    "agent": {"type": "string"},
                    "prompt": {"type": "string"}
                },
                "required": ["agent", "prompt"]
            }),
        }
    }

    fn approval(&self) -> ApprovalPolicy {
        if self.handoff {
            ApprovalPolicy::Ask
        } else {
            ApprovalPolicy::Auto
        }
    }

    async fn execute(&self, ctx: &ToolContext, args: Value) -> Result<ToolOutput, ToolError> {
        let agent_name = args
            .get("agent")
            .and_then(Value::as_str)
            .ok_or_else(|| ToolError::InvalidArguments("agent is required".to_owned()))?;
        let prompt = args
            .get("prompt")
            .and_then(Value::as_str)
            .ok_or_else(|| ToolError::InvalidArguments("prompt is required".to_owned()))?;
        let mut tx = self
            .store
            .begin_tenant(ctx.tenant_id)
            .await
            .map_err(|err| ToolError::Daemon(err.to_string()))?;
        let agent = agents::find_enabled_by_name(&mut tx, ctx.space_id, agent_name)
            .await
            .map_err(|err| ToolError::Daemon(err.to_string()))?;
        let parent = runs::get(&mut tx, ctx.run_id)
            .await
            .map_err(|err| ToolError::Daemon(err.to_string()))?;
        let run = runs::create(
            &mut tx,
            runs::NewRun {
                session_id: ctx.session_id,
                parent_run_id: Some(ctx.run_id),
                agent_id: Some(agent.id),
                created_by_user_id: parent.created_by_user_id,
                model: &agent.model,
                budget: Some(inherit_budget(parent.budget, agent.budget.clone())),
            },
        )
        .await
        .map_err(|err| ToolError::Daemon(err.to_string()))?;
        messages::insert(
            &mut tx,
            messages::NewMessage {
                session_id: ctx.session_id,
                role: lanting_types::Role::User,
                parts: &[lanting_types::Part::Text {
                    text: prompt.to_owned(),
                }],
                run_id: Some(run.id),
            },
        )
        .await
        .map_err(|err| ToolError::Daemon(err.to_string()))?;
        tx.commit()
            .await
            .map_err(|err| ToolError::Daemon(err.to_string()))?;
        Ok(ToolOutput {
            content: format!("subrun_id={} agent={agent_name}", run.id),
            is_error: false,
            image_urls: Vec::new(),
            video_urls: Vec::new(),
            file_outputs: Vec::new(),
        })
    }
}

fn inherit_budget(parent: Value, child: Value) -> Value {
    let mut merged = child.as_object().cloned().unwrap_or_default();
    let Some(parent) = parent.as_object() else {
        return Value::Object(merged);
    };
    if let Some(workspace_root) = parent.get("workspace_root").and_then(Value::as_str) {
        merged
            .entry("workspace_root".to_owned())
            .or_insert_with(|| Value::String(workspace_root.to_owned()));
    }
    for key in [
        "max_steps",
        "max_tokens",
        "max_wall_time_secs",
        "max_tool_calls",
    ] {
        if let Some(parent_limit) = parent.get(key).and_then(Value::as_u64) {
            let child_limit = merged.get(key).and_then(Value::as_u64);
            let limit = if key == "max_steps" {
                match (parent_limit, child_limit) {
                    (0, Some(child_limit)) => child_limit,
                    (0, None) => continue,
                    (parent_limit, Some(0) | None) => parent_limit,
                    (parent_limit, Some(child_limit)) => child_limit.min(parent_limit),
                }
            } else {
                child_limit.map_or(parent_limit, |child_limit| child_limit.min(parent_limit))
            };
            merged.insert(key.to_owned(), Value::from(limit));
        }
    }
    Value::Object(merged)
}

struct SkillLoadTool {
    registry: Arc<SkillRegistry>,
    template: Option<String>,
}

impl SkillLoadTool {
    fn new(registry: Arc<SkillRegistry>, template: Option<String>) -> Self {
        Self { registry, template }
    }
}

#[async_trait]
impl Tool for SkillLoadTool {
    fn spec(&self) -> ToolSpec {
        let catalog = self
            .registry
            .catalog()
            .into_iter()
            .map(|skill| format!("{}: {}", skill.name, skill.description))
            .collect::<Vec<_>>()
            .join("; ");
        ToolSpec {
            name: "skill_load".to_owned(),
            description: format!("Load the full instructions for one skill. Catalog: {catalog}"),
            schema: json!({
                "type": "object",
                "properties": {"name": {"type": "string"}},
                "required": ["name"]
            }),
        }
    }

    fn approval(&self) -> ApprovalPolicy {
        ApprovalPolicy::Auto
    }

    async fn execute(&self, ctx: &ToolContext, args: Value) -> Result<ToolOutput, ToolError> {
        let name = args
            .get("name")
            .and_then(Value::as_str)
            .ok_or_else(|| ToolError::InvalidArguments("name is required".to_owned()))?;
        let skill = self
            .registry
            .load(name)
            .ok_or_else(|| ToolError::InvalidArguments(format!("unknown skill: {name}")))?;
        let mut materialized = Vec::new();
        let mut skipped = Vec::new();
        if let (Some(template), Some(computer)) = (&self.template, ctx.computer_id) {
            let base = template
                .replace("{computer_id}", &computer.to_string())
                .replace("{tenant_id}", &ctx.tenant_id.to_string())
                .replace("{space_id}", &ctx.space_id.to_string())
                .replace(
                    "{user_id}",
                    &ctx.user_id.map(|user| user.to_string()).unwrap_or_default(),
                );
            let safe_name: String = name
                .chars()
                .map(|character| {
                    if character.is_ascii_alphanumeric() || matches!(character, '-' | '_') {
                        character
                    } else {
                        '-'
                    }
                })
                .collect();
            for (path, bytes) in &skill.files {
                let destination = format!(".lanting/skills/{safe_name}/{path}");
                if let Ok(content) = std::str::from_utf8(bytes) {
                    computerd_client()
                        .put(format!("{}/fs/write", base.trim_end_matches('/')))
                        .header("X-Lanting-Permission-Mode", &ctx.permission_mode)
                        .json(&FsWriteRequest {
                            path: destination.clone(),
                            content: content.to_owned(),
                        })
                        .send()
                        .await
                        .and_then(reqwest::Response::error_for_status)
                        .map_err(|err| ToolError::Daemon(err.to_string()))?;
                } else if base.contains("/local-executor/proxy/") {
                    use base64::Engine as _;
                    computerd_client()
                        .put(format!("{}/fs/write-bytes", base.trim_end_matches('/')))
                        .header("X-Lanting-Permission-Mode", &ctx.permission_mode)
                        .json(&json!({
                            "path": destination,
                            "content_base64": base64::engine::general_purpose::STANDARD
                                .encode(bytes),
                        }))
                        .send()
                        .await
                        .and_then(reqwest::Response::error_for_status)
                        .map_err(|err| ToolError::Daemon(err.to_string()))?;
                } else {
                    skipped.push(path.clone());
                    continue;
                }
                materialized.push(destination);
            }
        }
        Ok(ToolOutput {
            content: format!(
                "{}\n\nscripts={:?}\nassets={:?}\nfiles={:?}\nmaterialized={:?}\nskipped_binary={:?}",
                skill.body,
                skill.metadata.scripts,
                skill.metadata.assets,
                skill.files.keys().collect::<Vec<_>>(),
                materialized,
                skipped
            ),
            is_error: false,
            image_urls: Vec::new(),
            video_urls: Vec::new(),
            file_outputs: Vec::new(),
        })
    }
}

#[async_trait]
impl ToolExecutor for ToolRegistry {
    fn specs(&self) -> Vec<ToolSpec> {
        let mut specs: Vec<_> = self.tools.values().map(|tool| tool.spec()).collect();
        specs.sort_by(|a, b| a.name.cmp(&b.name));
        specs
    }

    fn approval(&self, name: &str) -> ApprovalPolicy {
        self.tools
            .get(name)
            .map(|tool| tool.approval())
            .unwrap_or(ApprovalPolicy::Deny)
    }

    async fn execute(
        &self,
        ctx: &ToolContext,
        name: &str,
        args: Value,
    ) -> Result<ToolOutput, ToolError> {
        let tool = self
            .tools
            .get(name)
            .ok_or_else(|| ToolError::Unknown(name.to_owned()))?;
        tool.execute(ctx, args).await
    }
}

fn resolve_workspace_path(root: &str, requested: Option<&str>) -> String {
    let root = root.trim().trim_end_matches(['/', '\\']);
    let requested = requested.unwrap_or_default().trim();
    if requested.is_empty() || requested == "." {
        return root.to_owned();
    }
    let bytes = requested.as_bytes();
    let absolute = requested.starts_with('/')
        || requested.starts_with("\\\\")
        || (bytes.len() >= 3
            && bytes[0].is_ascii_alphabetic()
            && bytes[1] == b':'
            && matches!(bytes[2], b'/' | b'\\'));
    if absolute {
        requested.to_owned()
    } else {
        format!("{root}/{requested}")
    }
}

struct ComputerExecTool {
    client: reqwest::Client,
    template: String,
}

impl ComputerExecTool {
    fn new(template: String) -> Self {
        Self {
            client: computerd_client(),
            template,
        }
    }
}

#[async_trait]
impl Tool for ComputerExecTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "computer_exec".to_owned(),
            description: "Run a shell command in the attached local or cloud computer workspace"
                .to_owned(),
            schema: json!({
                "type": "object",
                "properties": {
                    "command": {"type": "string"},
                    "cwd": {"type": "string"},
                    "timeout_ms": {"type": "integer"}
                },
                "required": ["command"]
            }),
        }
    }

    fn approval(&self) -> ApprovalPolicy {
        ApprovalPolicy::Ask
    }

    async fn execute(&self, ctx: &ToolContext, args: Value) -> Result<ToolOutput, ToolError> {
        let mut request: ExecRequest = serde_json::from_value(args)
            .map_err(|err| ToolError::InvalidArguments(err.to_string()))?;
        if let Some(root) = ctx.workspace_root.as_deref() {
            request.cwd = Some(resolve_workspace_path(root, request.cwd.as_deref()));
        }
        let computer = ctx.computer_id.ok_or(ToolError::NoComputer)?;
        let base = self
            .template
            .replace("{computer_id}", &computer.to_string())
            .replace("{tenant_id}", &ctx.tenant_id.to_string())
            .replace("{space_id}", &ctx.space_id.to_string())
            .replace(
                "{user_id}",
                &ctx.user_id.map(|user| user.to_string()).unwrap_or_default(),
            );
        let result = self
            .client
            .post(format!("{}/exec", base.trim_end_matches('/')))
            .header("X-Lanting-Permission-Mode", &ctx.permission_mode)
            .json(&request)
            .send()
            .await
            .map_err(|err| ToolError::Daemon(err.to_string()))?
            .error_for_status()
            .map_err(|err| ToolError::Daemon(err.to_string()))?
            .json::<lanting_computerd::ops::ExecResponse>()
            .await
            .map_err(|err| ToolError::Daemon(err.to_string()))?;
        Ok(ToolOutput {
            content: format!(
                "exit_code={:?}\nstdout:\n{}\nstderr:\n{}",
                result.exit_code, result.stdout, result.stderr
            ),
            is_error: result.exit_code != Some(0),
            image_urls: Vec::new(),
            video_urls: Vec::new(),
            file_outputs: Vec::new(),
        })
    }
}

struct ComputerFsTool {
    client: reqwest::Client,
    template: String,
}

impl ComputerFsTool {
    fn new(template: String) -> Self {
        Self {
            client: computerd_client(),
            template,
        }
    }
}

#[async_trait]
impl Tool for ComputerFsTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "computer_fs".to_owned(),
            description:
                "List, read, or write files in the attached local or cloud computer workspace"
                    .to_owned(),
            schema: json!({
                "type": "object",
                "properties": {
                    "action": {"enum": ["list", "read", "write"]},
                    "path": {"type": "string"},
                    "content": {"type": "string"}
                },
                "required": ["action", "path"]
            }),
        }
    }

    fn approval(&self) -> ApprovalPolicy {
        ApprovalPolicy::Ask
    }

    async fn execute(&self, ctx: &ToolContext, args: Value) -> Result<ToolOutput, ToolError> {
        let action = args
            .get("action")
            .and_then(Value::as_str)
            .ok_or_else(|| ToolError::InvalidArguments("action is required".to_owned()))?;
        let path = args
            .get("path")
            .and_then(Value::as_str)
            .ok_or_else(|| ToolError::InvalidArguments("path is required".to_owned()))?;
        let path = ctx
            .workspace_root
            .as_deref()
            .map(|root| resolve_workspace_path(root, Some(path)))
            .unwrap_or_else(|| path.to_owned());
        let computer = ctx.computer_id.ok_or(ToolError::NoComputer)?;
        let base = self
            .template
            .replace("{computer_id}", &computer.to_string())
            .replace("{tenant_id}", &ctx.tenant_id.to_string())
            .replace("{space_id}", &ctx.space_id.to_string())
            .replace(
                "{user_id}",
                &ctx.user_id.map(|user| user.to_string()).unwrap_or_default(),
            );
        let base = base.trim_end_matches('/');
        let content = match action {
            "list" => self
                .client
                .get(format!("{base}/fs"))
                .query(&[("path", path.as_str())])
                .header("X-Lanting-Permission-Mode", &ctx.permission_mode)
                .send()
                .await
                .and_then(reqwest::Response::error_for_status)
                .map_err(|err| ToolError::Daemon(err.to_string()))?
                .text()
                .await
                .map_err(|err| ToolError::Daemon(err.to_string()))?,
            "read" => self
                .client
                .get(format!("{base}/fs/read"))
                .query(&[("path", path.as_str())])
                .header("X-Lanting-Permission-Mode", &ctx.permission_mode)
                .send()
                .await
                .and_then(reqwest::Response::error_for_status)
                .map_err(|err| ToolError::Daemon(err.to_string()))?
                .text()
                .await
                .map_err(|err| ToolError::Daemon(err.to_string()))?,
            "write" => {
                let content = args.get("content").and_then(Value::as_str).ok_or_else(|| {
                    ToolError::InvalidArguments("content is required for write".to_owned())
                })?;
                self.client
                    .put(format!("{base}/fs/write"))
                    .header("X-Lanting-Permission-Mode", &ctx.permission_mode)
                    .json(&FsWriteRequest {
                        path: path.clone(),
                        content: content.to_owned(),
                    })
                    .send()
                    .await
                    .and_then(reqwest::Response::error_for_status)
                    .map_err(|err| ToolError::Daemon(err.to_string()))?;
                format!("wrote {path}")
            }
            other => {
                return Err(ToolError::InvalidArguments(format!(
                    "unsupported action {other}"
                )));
            }
        };
        Ok(ToolOutput {
            content,
            is_error: false,
            image_urls: Vec::new(),
            video_urls: Vec::new(),
            file_outputs: Vec::new(),
        })
    }
}

struct BrowserTool {
    client: reqwest::Client,
    template: String,
}

impl BrowserTool {
    fn new(template: String) -> Self {
        Self {
            client: computerd_client(),
            template,
        }
    }
}

#[async_trait]
impl Tool for BrowserTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "browser".to_owned(),
            description: "Control the headless browser inside the attached computer: open a URL, inspect interactive elements with refs, click or type, press keys, scroll, navigate history and capture screenshots".to_owned(),
            schema: json!({
                "type": "object",
                "properties": {
                    "action": {
                        "enum": ["open", "snapshot", "click", "type", "key", "scroll", "back", "forward", "screenshot"]
                    },
                    "url": {"type": "string"},
                    "ref": {"type": "string"},
                    "selector": {"type": "string"},
                    "text": {"type": "string"},
                    "key": {"type": "string"},
                    "amount": {"type": "integer", "minimum": -5000, "maximum": 5000},
                    "full_page": {"type": "boolean"}
                },
                "required": ["action"]
            }),
        }
    }

    fn approval(&self) -> ApprovalPolicy {
        ApprovalPolicy::Ask
    }

    async fn execute(&self, ctx: &ToolContext, args: Value) -> Result<ToolOutput, ToolError> {
        let request: BrowserRequest = serde_json::from_value(args)
            .map_err(|err| ToolError::InvalidArguments(err.to_string()))?;
        if request.action.trim().is_empty() {
            return Err(ToolError::InvalidArguments("action is required".to_owned()));
        }
        let computer = ctx.computer_id.ok_or(ToolError::NoComputer)?;
        let base = self
            .template
            .replace("{computer_id}", &computer.to_string())
            .replace("{tenant_id}", &ctx.tenant_id.to_string())
            .replace("{space_id}", &ctx.space_id.to_string())
            .replace(
                "{user_id}",
                &ctx.user_id.map(|user| user.to_string()).unwrap_or_default(),
            );
        let response = self
            .client
            .post(format!("{}/browser", base.trim_end_matches('/')))
            .header("X-Lanting-Permission-Mode", &ctx.permission_mode)
            .json(&request)
            .send()
            .await
            .map_err(|err| ToolError::Daemon(err.to_string()))?;
        if !response.status().is_success() {
            let status = response.status();
            let body = response.text().await.unwrap_or_default();
            return Err(ToolError::Daemon(format!(
                "browser action failed ({status}): {body}"
            )));
        }
        let result = response
            .json::<BrowserResponse>()
            .await
            .map_err(|err| ToolError::Daemon(err.to_string()))?;
        let image_urls = result
            .screenshot_png_base64
            .as_ref()
            .map(|data| vec![format!("data:image/png;base64,{data}")])
            .unwrap_or_default();
        let content = json!({
            "action": result.action,
            "url": result.url,
            "title": result.title,
            "text": result.text,
            "elements": result.elements,
        })
        .to_string();
        Ok(ToolOutput {
            content,
            is_error: false,
            image_urls,
            video_urls: Vec::new(),
            file_outputs: Vec::new(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inherited_budget_preserves_a_child_step_limit_under_an_unlimited_parent() {
        assert_eq!(
            inherit_budget(json!({"max_steps": 0}), json!({"max_steps": 16})),
            json!({"max_steps": 16})
        );
    }

    #[test]
    fn inherited_budget_caps_unlimited_child_steps_with_the_parent_limit() {
        assert_eq!(
            inherit_budget(json!({"max_steps": 32}), json!({"max_steps": 0})),
            json!({"max_steps": 32})
        );
    }

    #[test]
    fn inherited_budget_keeps_the_parent_workspace_root() {
        assert_eq!(
            inherit_budget(
                json!({"workspace_root": "/home/member/project"}),
                json!({"max_steps": 8})
            ),
            json!({
                "max_steps": 8,
                "workspace_root": "/home/member/project"
            })
        );
    }

    #[test]
    fn workspace_paths_default_and_resolve_relative_paths() {
        assert_eq!(
            resolve_workspace_path("/home/member/project", None),
            "/home/member/project"
        );
        assert_eq!(
            resolve_workspace_path("/home/member/project", Some("src")),
            "/home/member/project/src"
        );
        assert_eq!(
            resolve_workspace_path("/home/member/project", Some("/tmp/other")),
            "/tmp/other"
        );
    }

    async fn insert_searchable_document(
        store: &Store,
        tenant: TenantId,
        space: SpaceId,
        collection: CollectionId,
        name: &str,
        content: &str,
    ) {
        let mut tx = store
            .begin_tenant(tenant)
            .await
            .expect("begin document fixture");
        let document = lanting_store::documents::create(
            &mut tx,
            lanting_store::documents::NewDocument {
                space_id: space,
                collection_id: Some(collection),
                name,
                mime: "text/plain",
                content,
                object_key: None,
                byte_size: content.len() as i64,
            },
        )
        .await
        .expect("create searchable document");
        lanting_store::chunks::insert_many(
            &mut tx,
            document.id,
            &[lanting_store::chunks::NewChunk {
                chunk_index: 0,
                content,
                page: Some(1),
                char_offset: 0,
                embedding: None,
            }],
        )
        .await
        .expect("insert searchable chunk");
        tx.commit().await.expect("commit document fixture");
    }

    #[test]
    fn registry_exposes_sorted_specs_and_policies() {
        let registry = ToolRegistry::new().with_computer_tools("http://127.0.0.1:7777");
        let names: Vec<_> = registry.specs().into_iter().map(|s| s.name).collect();
        assert_eq!(names, vec!["browser", "computer_exec", "computer_fs"]);
        assert_eq!(registry.approval("computer_exec"), ApprovalPolicy::Ask);
        assert_eq!(registry.approval("browser"), ApprovalPolicy::Ask);
        assert_eq!(registry.approval("unknown"), ApprovalPolicy::Deny);
    }

    #[tokio::test]
    async fn browser_tool_requires_an_attached_computer() {
        let registry = ToolRegistry::new().with_computer_tools("http://127.0.0.1:7777");
        let error = registry
            .execute(
                &ToolContext {
                    tenant_id: TenantId::new(uuid::Uuid::from_u128(1)),
                    space_id: SpaceId::new(uuid::Uuid::from_u128(2)),
                    session_id: SessionId::new(uuid::Uuid::from_u128(3)),
                    run_id: RunId::new(uuid::Uuid::from_u128(4)),
                    user_id: None,
                    agent_id: None,
                    computer_id: None,
                    workspace_root: None,
                    permission_mode: "request".to_owned(),
                },
                "browser",
                json!({"action": "snapshot"}),
            )
            .await
            .unwrap_err();
        assert_eq!(error, ToolError::NoComputer);
    }

    #[tokio::test]
    async fn browser_tool_forwards_actions_and_returns_screenshots() {
        let app = axum::Router::new().route(
            "/computers/{id}/browser",
            axum::routing::post(
                |axum::Json(request): axum::Json<BrowserRequest>| async move {
                    assert_eq!(request.action, "open");
                    assert_eq!(request.url.as_deref(), Some("https://example.com"));
                    axum::Json(BrowserResponse {
                        action: request.action,
                        url: "https://example.com/".to_owned(),
                        title: "Example".to_owned(),
                        text: "Example Domain".to_owned(),
                        elements: vec![],
                        screenshot_png_base64: Some("QUJD".to_owned()),
                    })
                },
            ),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        let registry = ToolRegistry::new()
            .with_computer_tools(format!("http://{addr}/computers/{{computer_id}}"));
        let output = registry
            .execute(
                &ToolContext {
                    tenant_id: TenantId::new(uuid::Uuid::from_u128(1)),
                    space_id: SpaceId::new(uuid::Uuid::from_u128(2)),
                    session_id: SessionId::new(uuid::Uuid::from_u128(3)),
                    run_id: RunId::new(uuid::Uuid::from_u128(4)),
                    user_id: None,
                    agent_id: None,
                    computer_id: Some(ComputerId::new(uuid::Uuid::from_u128(0x55))),
                    workspace_root: None,
                    permission_mode: "request".to_owned(),
                },
                "browser",
                json!({"action": "open", "url": "https://example.com"}),
            )
            .await
            .unwrap();
        assert!(output.content.contains("Example Domain"));
        assert_eq!(output.image_urls, vec!["data:image/png;base64,QUJD"]);
    }

    #[tokio::test]
    async fn agent_knowledge_search_rejects_collections_not_attached_to_the_agent() {
        let Some(url) = std::env::var("LANTING_TEST_DATABASE_URL")
            .ok()
            .filter(|value| !value.trim().is_empty())
        else {
            println!("skipping: set LANTING_TEST_DATABASE_URL to run knowledge tool tests");
            return;
        };
        let store = Store::connect(&url).await.expect("connect test database");
        let tenant = TenantId::new(uuid::Uuid::new_v4());
        let mut tx = store.begin_tenant(tenant).await.expect("begin tenant");
        lanting_store::tenants::create(
            &mut tx,
            &format!("tool-test-{}", uuid::Uuid::new_v4().simple()),
            "Tool Test",
        )
        .await
        .expect("create tenant");
        let space = lanting_store::spaces::create(&mut tx, "General")
            .await
            .expect("create space");
        let user = lanting_store::users::upsert_by_email(
            &mut tx,
            &format!("tool-{}@example.invalid", uuid::Uuid::new_v4()),
            "Tool User",
        )
        .await
        .expect("create user");
        let attached = lanting_store::collections::create(
            &mut tx,
            lanting_store::collections::NewCollection {
                space_id: space.id,
                project_id: None,
                name: "Attached",
            },
        )
        .await
        .expect("create attached collection");
        let other = lanting_store::collections::create(
            &mut tx,
            lanting_store::collections::NewCollection {
                space_id: space.id,
                project_id: None,
                name: "Other",
            },
        )
        .await
        .expect("create other collection");
        let empty_strings: Vec<String> = Vec::new();
        let agent = agents::create(
            &mut tx,
            agents::NewAgent {
                space_id: space.id,
                role: "",
                name: "knowledge-agent",
                description: "test",
                system_prompt: "",
                model: "mock-model",
                tools: &empty_strings,
                skills: &empty_strings,
                mcp_server_ids: &[],
                budget: None,
                conversation_starters: &empty_strings,
                knowledge_collection_ids: &[attached.id.into_inner()],
                actions: &serde_json::json!([]),
                created_by_user_id: user.id,
                visibility: "team",
            },
        )
        .await
        .expect("create agent");
        let session = sessions::create(
            &mut tx,
            sessions::NewSession {
                space_id: space.id,
                project_id: None,
                title: "Knowledge test",
                temporary: false,
                group_chat: false,
                created_by_user_id: Some(user.id),
            },
        )
        .await
        .expect("create session");
        let run = runs::create(
            &mut tx,
            runs::NewRun {
                session_id: session.id,
                parent_run_id: None,
                agent_id: Some(agent.id),
                created_by_user_id: Some(user.id),
                model: "mock-model",
                budget: None,
            },
        )
        .await
        .expect("create run");
        tx.commit().await.expect("commit");

        let registry = ToolRegistry::new().with_knowledge_search(store, None);
        let error = registry
            .execute(
                &ToolContext {
                    tenant_id: tenant,
                    space_id: space.id,
                    session_id: session.id,
                    run_id: run.id,
                    user_id: Some(user.id),
                    agent_id: Some(agent.id),
                    computer_id: None,
                    workspace_root: None,
                    permission_mode: "request".to_owned(),
                },
                "search_knowledge",
                json!({
                    "query": "anything",
                    "collection_id": other.id.to_string()
                }),
            )
            .await
            .unwrap_err();
        assert!(
            matches!(error, ToolError::InvalidArguments(message) if message.contains("not attached"))
        );
    }

    #[tokio::test]
    async fn knowledge_search_scopes_run_collections_without_project_or_agent_bypass() {
        let Some(url) = std::env::var("LANTING_TEST_DATABASE_URL")
            .ok()
            .filter(|value| !value.trim().is_empty())
        else {
            println!("skipping: set LANTING_TEST_DATABASE_URL to run knowledge tool tests");
            return;
        };
        let store = Store::connect(&url).await.expect("connect test database");
        let tenant = TenantId::new(uuid::Uuid::new_v4());
        let mut tx = store.begin_tenant(tenant).await.expect("begin tenant");
        lanting_store::tenants::create(
            &mut tx,
            &format!("knowledge-scope-{}", uuid::Uuid::new_v4().simple()),
            "Knowledge Scope",
        )
        .await
        .expect("create tenant");
        let space = lanting_store::spaces::create(&mut tx, "General")
            .await
            .expect("create space");
        let user = lanting_store::users::upsert_by_email(
            &mut tx,
            &format!("knowledge-scope-{}@example.invalid", uuid::Uuid::new_v4()),
            "Knowledge User",
        )
        .await
        .expect("create user");
        let project = lanting_store::projects::create(
            &mut tx,
            lanting_store::projects::NewProject {
                space_id: space.id,
                name: "Scoped project",
                instructions: "",
                default_model: None,
                repository_url: None,
                visibility: "space",
                created_by_user_id: Some(user.id),
            },
        )
        .await
        .expect("create project");
        let run_allowed = lanting_store::collections::create(
            &mut tx,
            lanting_store::collections::NewCollection {
                space_id: space.id,
                project_id: None,
                name: "Run allowed",
            },
        )
        .await
        .expect("create run-scoped collection");
        let run_denied = lanting_store::collections::create(
            &mut tx,
            lanting_store::collections::NewCollection {
                space_id: space.id,
                project_id: Some(project.id),
                name: "Run denied",
            },
        )
        .await
        .expect("create denied collection");
        let agent_default = lanting_store::collections::create(
            &mut tx,
            lanting_store::collections::NewCollection {
                space_id: space.id,
                project_id: None,
                name: "Agent default",
            },
        )
        .await
        .expect("create agent collection");
        let empty_strings: Vec<String> = Vec::new();
        let agent = agents::create(
            &mut tx,
            agents::NewAgent {
                space_id: space.id,
                role: "",
                name: "scoped-agent",
                description: "test",
                system_prompt: "",
                model: "mock-model",
                tools: &empty_strings,
                skills: &empty_strings,
                mcp_server_ids: &[],
                budget: None,
                conversation_starters: &empty_strings,
                knowledge_collection_ids: &[agent_default.id.into_inner()],
                actions: &serde_json::json!([]),
                created_by_user_id: user.id,
                visibility: "team",
            },
        )
        .await
        .expect("create agent");
        let session = sessions::create(
            &mut tx,
            sessions::NewSession {
                space_id: space.id,
                project_id: Some(project.id),
                title: "Knowledge scope",
                temporary: false,
                group_chat: false,
                created_by_user_id: Some(user.id),
            },
        )
        .await
        .expect("create session");
        let scoped_run = runs::create(
            &mut tx,
            runs::NewRun {
                session_id: session.id,
                parent_run_id: None,
                agent_id: Some(agent.id),
                created_by_user_id: Some(user.id),
                model: "mock-model",
                budget: Some(json!({
                    "knowledge_collection_ids": [run_allowed.id.to_string()]
                })),
            },
        )
        .await
        .expect("create run-scoped run");
        let agent_run = runs::create(
            &mut tx,
            runs::NewRun {
                session_id: session.id,
                parent_run_id: None,
                agent_id: Some(agent.id),
                created_by_user_id: Some(user.id),
                model: "mock-model",
                budget: None,
            },
        )
        .await
        .expect("create agent-default run");
        let unrestricted_run = runs::create(
            &mut tx,
            runs::NewRun {
                session_id: session.id,
                parent_run_id: None,
                agent_id: None,
                created_by_user_id: Some(user.id),
                model: "mock-model",
                budget: None,
            },
        )
        .await
        .expect("create unrestricted run");
        tx.commit().await.expect("commit fixture");

        insert_searchable_document(
            &store,
            tenant,
            space.id,
            run_allowed.id,
            "run-allowed",
            "scopeanchor allowedrun",
        )
        .await;
        insert_searchable_document(
            &store,
            tenant,
            space.id,
            run_denied.id,
            "run-denied",
            "scopeanchor deniedrun",
        )
        .await;
        insert_searchable_document(
            &store,
            tenant,
            space.id,
            agent_default.id,
            "agent-default",
            "scopeanchor agentdefault",
        )
        .await;

        let registry = ToolRegistry::new().with_knowledge_search(store, None);
        let context = |run_id: RunId, agent_id: Option<AgentId>| ToolContext {
            tenant_id: tenant,
            space_id: space.id,
            session_id: session.id,
            run_id,
            user_id: Some(user.id),
            agent_id,
            computer_id: None,
            workspace_root: None,
            permission_mode: "request".to_owned(),
        };
        let hit_names = |output: &ToolOutput| {
            let hits: Vec<Value> =
                serde_json::from_str(&output.content).expect("decode search output");
            let mut names = hits
                .iter()
                .map(|hit| hit["document_name"].as_str().unwrap().to_owned())
                .collect::<Vec<_>>();
            names.sort();
            names
        };

        let output = registry
            .execute(
                &context(scoped_run.id, Some(agent.id)),
                "search_knowledge",
                json!({
                    "query": "scopeanchor",
                    "project_id": project.id.to_string(),
                    "top_k": 20
                }),
            )
            .await
            .expect("run-scoped search ignores project and agent defaults");
        assert_eq!(hit_names(&output), vec!["run-allowed"]);

        let output = registry
            .execute(
                &context(scoped_run.id, Some(agent.id)),
                "search_knowledge",
                json!({
                    "query": "scopeanchor",
                    "collection_id": run_allowed.id.to_string(),
                    "top_k": 20
                }),
            )
            .await
            .expect("allowed explicit collection");
        assert_eq!(hit_names(&output), vec!["run-allowed"]);

        for collection in [run_denied.id, agent_default.id] {
            let error = registry
                .execute(
                    &context(scoped_run.id, Some(agent.id)),
                    "search_knowledge",
                    json!({
                        "query": "scopeanchor",
                        "collection_id": collection.to_string()
                    }),
                )
                .await
                .unwrap_err();
            assert!(
                matches!(error, ToolError::InvalidArguments(message) if message.contains("not attached"))
            );
        }

        let output = registry
            .execute(
                &context(agent_run.id, Some(agent.id)),
                "search_knowledge",
                json!({"query": "scopeanchor", "top_k": 20}),
            )
            .await
            .expect("agent default search");
        assert_eq!(hit_names(&output), vec!["agent-default"]);

        let output = registry
            .execute(
                &context(unrestricted_run.id, None),
                "search_knowledge",
                json!({"query": "scopeanchor", "top_k": 20}),
            )
            .await
            .expect("project-filtered unrestricted search");
        assert_eq!(hit_names(&output), vec!["run-denied"]);

        let output = registry
            .execute(
                &context(unrestricted_run.id, None),
                "search_knowledge",
                json!({
                    "query": "scopeanchor",
                    "project_id": "",
                    "top_k": 20
                }),
            )
            .await
            .expect("space-wide unrestricted search");
        assert_eq!(
            hit_names(&output),
            vec!["agent-default", "run-allowed", "run-denied"]
        );

        let output = registry
            .execute(
                &context(unrestricted_run.id, None),
                "search_knowledge",
                json!({
                    "query": "scopeanchor",
                    "collection_id": run_denied.id.to_string(),
                    "project_id": "",
                    "top_k": 20
                }),
            )
            .await
            .expect("unrestricted explicit collection search");
        assert_eq!(hit_names(&output), vec!["run-denied"]);
    }

    #[tokio::test]
    async fn skill_load_uses_progressive_disclosure() {
        let mut skills = SkillRegistry::new();
        skills
            .register_markdown("---\nname: demo\ndescription: Demo skill\n---\nFull body")
            .unwrap();
        let registry = ToolRegistry::new().with_skills(Arc::new(skills));
        let spec = registry
            .specs()
            .into_iter()
            .find(|spec| spec.name == "skill_load")
            .unwrap();
        assert!(spec.description.contains("demo: Demo skill"));
        assert_eq!(registry.approval("skill_load"), ApprovalPolicy::Auto);
        let output = registry
            .execute(
                &ToolContext {
                    tenant_id: TenantId::new(uuid::Uuid::from_u128(1)),
                    space_id: SpaceId::new(uuid::Uuid::from_u128(2)),
                    session_id: SessionId::new(uuid::Uuid::from_u128(3)),
                    run_id: RunId::new(uuid::Uuid::from_u128(4)),
                    user_id: None,
                    agent_id: None,
                    computer_id: None,
                    workspace_root: None,
                    permission_mode: "request".to_owned(),
                },
                "skill_load",
                json!({"name": "demo"}),
            )
            .await
            .unwrap();
        assert!(output.content.contains("Full body"));
    }

    #[test]
    fn web_tools_register_only_when_configured() {
        let disabled = ToolRegistry::new().with_web_tools(None, Vec::new());
        assert!(disabled.specs().is_empty());

        let enabled = ToolRegistry::new().with_web_tools(
            Some("https://search.example".to_owned()),
            vec!["docs.example".to_owned()],
        );
        let names: Vec<_> = enabled.specs().into_iter().map(|spec| spec.name).collect();
        assert_eq!(names, vec!["deep_research", "web_fetch", "web_search"]);
        assert_eq!(enabled.approval("web_search"), ApprovalPolicy::Auto);
        assert_eq!(enabled.approval("web_fetch"), ApprovalPolicy::Auto);
        assert_eq!(enabled.approval("deep_research"), ApprovalPolicy::Auto);
    }

    #[test]
    fn web_fetch_allowlist_matches_exact_and_subdomain_hosts() {
        let tool = WebFetchTool::new(normalize_hosts(vec![
            "Docs.Example.".to_owned(),
            ".example.org".to_owned(),
        ]));
        assert!(host_allowed(&tool.hosts, "docs.example"));
        assert!(host_allowed(&tool.hosts, "api.docs.example"));
        assert!(host_allowed(&tool.hosts, "example.org"));
        assert!(host_allowed(&tool.hosts, "sub.example.org"));
        assert!(!host_allowed(&tool.hosts, "evil-example.org"));
        assert!(!host_allowed(&tool.hosts, "example.com"));
    }

    #[test]
    fn deep_research_queries_expand_with_depth() {
        assert_eq!(research_queries("rust async", 1), vec!["rust async"]);
        assert_eq!(
            research_queries("rust async", 2),
            vec!["rust async", "rust async analysis"]
        );
        let deep = research_queries("rust async", 3);
        assert_eq!(deep.len(), 4);
        assert!(deep[2].contains("latest research"));
        assert!(deep[3].contains("limitations"));
    }

    #[tokio::test]
    async fn deep_research_fans_out_searches_and_fetches_allowlisted_pages() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let base = format!("http://{addr}");
        let page_url = format!("{base}/page");
        let page_for_server = page_url.clone();
        let server = tokio::spawn(async move {
            loop {
                let Ok((mut stream, _)) = listener.accept().await else {
                    break;
                };
                let mut buf = vec![0u8; 4096];
                let read = stream.read(&mut buf).await.unwrap_or(0);
                let request = String::from_utf8_lossy(&buf[..read]).to_string();
                let (content_type, body) = if request.starts_with("GET /search") {
                    (
                        "application/json",
                        json!({
                            "results": [
                                {
                                    "title": "Rust guide",
                                    "url": page_for_server,
                                    "content": "Guide snippet",
                                    "engine": "test"
                                },
                                {
                                    "title": "Duplicate",
                                    "url": format!("{page_for_server}/"),
                                    "content": "duplicate",
                                    "engine": "test"
                                }
                            ]
                        })
                        .to_string(),
                    )
                } else {
                    (
                        "text/html",
                        "<html><body><script>x</script><p>Useful evidence about Rust async runtimes.</p></body></html>".to_owned(),
                    )
                };
                let response = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(response.as_bytes()).await;
            }
        });

        let tool = DeepResearchTool::new(base, normalize_hosts(vec!["127.0.0.1".to_owned()]));
        let output = tool
            .execute(
                &ToolContext {
                    tenant_id: TenantId::new(uuid::Uuid::from_u128(1)),
                    space_id: SpaceId::new(uuid::Uuid::from_u128(2)),
                    session_id: SessionId::new(uuid::Uuid::from_u128(3)),
                    run_id: RunId::new(uuid::Uuid::from_u128(4)),
                    user_id: None,
                    agent_id: None,
                    computer_id: None,
                    workspace_root: None,
                    permission_mode: "request".to_owned(),
                },
                json!({"query": "rust async", "depth": 2, "max_sources": 3}),
            )
            .await
            .unwrap();
        server.abort();

        let value: Value = serde_json::from_str(&output.content).unwrap();
        assert_eq!(value["query"], json!("rust async"));
        assert_eq!(value["queries"].as_array().unwrap().len(), 2);
        assert_eq!(value["source_count"], json!(1));
        assert_eq!(value["fetched_count"], json!(1));
        assert_eq!(value["sources"][0]["fetched"], json!(true));
        assert!(
            value["sources"][0]["excerpt"]
                .as_str()
                .unwrap()
                .contains("Useful evidence")
        );
    }

    #[test]
    fn html_to_text_removes_scripts_styles_and_decodes_entities() {
        let text = html_to_text(
            "<html><head><style>body{color:red}</style><script>alert('x')</script></head>\
             <body><h1>Hello &amp; welcome</h1><p>Use &lt;Rust&gt;.</p></body></html>",
        );
        assert_eq!(text, "Hello & welcome Use <Rust>.");
    }

    #[test]
    fn http_action_builds_schema_url_query_and_auth_policy() {
        let tool = HttpActionTool::new(
            StoredAgentAction {
                name: "lookupUser".to_owned(),
                description: "Look up a user".to_owned(),
                method: "GET".to_owned(),
                url: "https://api.example.invalid/users/{id}".to_owned(),
                parameters: vec![
                    lanting_store::agent_actions::AgentActionParameter {
                        name: "id".to_owned(),
                        location: "path".to_owned(),
                        description: Some("User id".to_owned()),
                        required: true,
                        schema: json!({"type": "string"}),
                    },
                    lanting_store::agent_actions::AgentActionParameter {
                        name: "verbose".to_owned(),
                        location: "query".to_owned(),
                        description: None,
                        required: false,
                        schema: json!({"type": "boolean"}),
                    },
                ],
                request_body: None,
                request_body_required: false,
                auth_type: AgentActionAuthType::ApiKey,
                auth_name: Some("X-API-Key".to_owned()),
                auth_location: Some("header".to_owned()),
                secret_ciphertext: None,
                secret_nonce: None,
                oauth_authorization_url: None,
                oauth_token_url: None,
                oauth_client_id: None,
                oauth_client_secret_ciphertext: None,
                oauth_client_secret_nonce: None,
                oauth_scopes: Vec::new(),
                oauth_token_exchange_method: None,
            },
            Some("secret".to_owned()),
        )
        .unwrap();
        let spec = tool.spec();
        assert_eq!(spec.name, "action:lookupUser");
        assert_eq!(spec.schema["required"], json!(["id"]));
        assert_eq!(tool.approval(), ApprovalPolicy::Auto);
        let url = tool
            .render_url(&json!({"id": "a b", "verbose": true}))
            .unwrap();
        assert_eq!(
            url.as_str(),
            "https://api.example.invalid/users/a%20b?verbose=true"
        );

        let write = HttpActionTool::new(
            StoredAgentAction {
                name: "createUser".to_owned(),
                description: "Create a user".to_owned(),
                method: "POST".to_owned(),
                url: "https://api.example.invalid/users".to_owned(),
                parameters: Vec::new(),
                request_body: Some(json!({"type": "object"})),
                request_body_required: true,
                auth_type: AgentActionAuthType::Bearer,
                auth_name: None,
                auth_location: None,
                secret_ciphertext: None,
                secret_nonce: None,
                oauth_authorization_url: None,
                oauth_token_url: None,
                oauth_client_id: None,
                oauth_client_secret_ciphertext: None,
                oauth_client_secret_nonce: None,
                oauth_scopes: Vec::new(),
                oauth_token_exchange_method: None,
            },
            Some("token".to_owned()),
        )
        .unwrap();
        assert_eq!(write.approval(), ApprovalPolicy::Ask);
        assert_eq!(write.spec().schema["required"], json!(["body"]));
        assert!(
            HttpActionTool::new(
                StoredAgentAction {
                    name: "bad".to_owned(),
                    description: String::new(),
                    method: "GET".to_owned(),
                    url: "http://127.0.0.1/private".to_owned(),
                    parameters: Vec::new(),
                    request_body: None,
                    request_body_required: false,
                    auth_type: AgentActionAuthType::None,
                    auth_name: None,
                    auth_location: None,
                    secret_ciphertext: None,
                    secret_nonce: None,
                    oauth_authorization_url: None,
                    oauth_token_url: None,
                    oauth_client_id: None,
                    oauth_client_secret_ciphertext: None,
                    oauth_client_secret_nonce: None,
                    oauth_scopes: Vec::new(),
                    oauth_token_exchange_method: None,
                },
                None,
            )
            .is_err()
        );
    }

    #[test]
    fn http_action_accepts_per_user_oauth_bearer_tokens() {
        let tool = HttpActionTool::new(
            StoredAgentAction {
                name: "oauthLookup".to_owned(),
                description: "Look up a user with OAuth".to_owned(),
                method: "GET".to_owned(),
                url: "https://api.example.invalid/users".to_owned(),
                parameters: Vec::new(),
                request_body: None,
                request_body_required: false,
                auth_type: AgentActionAuthType::OAuth,
                auth_name: None,
                auth_location: None,
                secret_ciphertext: None,
                secret_nonce: None,
                oauth_authorization_url: Some("https://auth.example.invalid/authorize".to_owned()),
                oauth_token_url: Some("https://auth.example.invalid/token".to_owned()),
                oauth_client_id: Some("client-1".to_owned()),
                oauth_client_secret_ciphertext: None,
                oauth_client_secret_nonce: None,
                oauth_scopes: vec!["read".to_owned()],
                oauth_token_exchange_method: Some("default".to_owned()),
            },
            Some("oauth-access-token".to_owned()),
        )
        .unwrap();
        assert_eq!(tool.spec().name, "action:oauthLookup");
        assert_eq!(tool.approval(), ApprovalPolicy::Auto);
        assert!(
            HttpActionTool::new(
                StoredAgentAction {
                    name: "missingToken".to_owned(),
                    description: String::new(),
                    method: "GET".to_owned(),
                    url: "https://api.example.invalid/users".to_owned(),
                    parameters: Vec::new(),
                    request_body: None,
                    request_body_required: false,
                    auth_type: AgentActionAuthType::OAuth,
                    auth_name: None,
                    auth_location: None,
                    secret_ciphertext: None,
                    secret_nonce: None,
                    oauth_authorization_url: None,
                    oauth_token_url: None,
                    oauth_client_id: None,
                    oauth_client_secret_ciphertext: None,
                    oauth_client_secret_nonce: None,
                    oauth_scopes: Vec::new(),
                    oauth_token_exchange_method: None,
                },
                None,
            )
            .is_err()
        );
    }

    #[test]
    fn schedule_task_args_normalize_weekly_schedules_and_validate_timezone() {
        let parsed = parse_schedule_task_args(&json!({
            "name": "Weekly review",
            "prompt": "Summarize the week",
            "schedule_kind": "weekly",
            "timezone": "Asia/Shanghai",
            "run_time": "09:30",
            "weekdays": [5, 1, 5],
            "model": "openai:gpt-4o"
        }))
        .unwrap();
        assert_eq!(parsed.schedule.kind, ScheduleKind::Weekly);
        assert_eq!(parsed.schedule.weekdays, vec![1, 5]);
        assert_eq!(parsed.schedule.timezone, "Asia/Shanghai");
        assert_eq!(parsed.model.as_deref(), Some("openai:gpt-4o"));

        let error = parse_schedule_task_args(&json!({
            "name": "Daily digest",
            "prompt": "Summarize news",
            "schedule_kind": "daily",
            "run_time": "09:00"
        }))
        .unwrap_err();
        assert!(
            matches!(error, ToolError::InvalidArguments(message) if message.contains("timezone"))
        );

        let error = parse_schedule_task_args(&json!({
            "name": "Bad time",
            "prompt": "Prompt",
            "schedule_kind": "daily",
            "timezone": "UTC",
            "run_time": "25:99"
        }))
        .unwrap_err();
        assert!(
            matches!(error, ToolError::InvalidArguments(message) if message.contains("run_time"))
        );
    }

    #[test]
    fn task_patch_supports_partial_updates_and_model_clearing() {
        let patch = parse_task_patch(&json!({
            "name": "Morning digest",
            "run_time": "08:15",
            "weekdays": [3, 1, 3],
            "model": null
        }))
        .unwrap();
        assert_eq!(patch.name.as_deref(), Some("Morning digest"));
        assert_eq!(patch.weekdays, Some(vec![1, 3]));
        assert_eq!(patch.model, Some(None));
        assert_eq!(patch.run_time, NaiveTime::from_hms_opt(8, 15, 0));
        let error = parse_task_patch(&json!({})).unwrap_err();
        assert!(
            matches!(error, ToolError::InvalidArguments(message) if message.contains("at least one"))
        );
        let error = parse_task_patch(&json!({"schedule_kind": "yearly"})).unwrap_err();
        assert!(
            matches!(error, ToolError::InvalidArguments(message) if message.contains("schedule_kind"))
        );
    }

    #[tokio::test]
    async fn schedule_task_tool_creates_an_approved_task_inheriting_the_project() {
        let Some(url) = std::env::var("LANTING_TEST_DATABASE_URL")
            .ok()
            .filter(|value| !value.trim().is_empty())
        else {
            println!("skipping: set LANTING_TEST_DATABASE_URL to run task tool tests");
            return;
        };
        let store = Store::connect(&url).await.expect("connect test database");
        let tenant = TenantId::new(uuid::Uuid::new_v4());
        let mut tx = store.begin_tenant(tenant).await.expect("begin tenant");
        lanting_store::tenants::create(
            &mut tx,
            &format!("task-tool-test-{}", uuid::Uuid::new_v4().simple()),
            "Task Tool Test",
        )
        .await
        .expect("create tenant");
        let space = lanting_store::spaces::create(&mut tx, "General")
            .await
            .expect("create space");
        let user = lanting_store::users::upsert_by_email(
            &mut tx,
            &format!("task-tool-{}@example.invalid", uuid::Uuid::new_v4()),
            "Task Tool User",
        )
        .await
        .expect("create user");
        let project = lanting_store::projects::create(
            &mut tx,
            lanting_store::projects::NewProject {
                space_id: space.id,
                name: "Weekly planning",
                instructions: "",
                default_model: None,
                repository_url: None,
                visibility: "space",
                created_by_user_id: Some(user.id),
            },
        )
        .await
        .expect("create project");
        let session = sessions::create(
            &mut tx,
            sessions::NewSession {
                space_id: space.id,
                project_id: Some(project.id),
                title: "Planning",
                temporary: false,
                group_chat: false,
                created_by_user_id: Some(user.id),
            },
        )
        .await
        .expect("create session");
        tx.commit().await.expect("commit");

        let registry = ToolRegistry::new().with_task_tools(store.clone());
        assert_eq!(registry.approval("schedule_task"), ApprovalPolicy::Ask);
        assert_eq!(registry.approval("list_tasks"), ApprovalPolicy::Auto);
        assert_eq!(registry.approval("manage_task"), ApprovalPolicy::Ask);
        let context = ToolContext {
            tenant_id: tenant,
            space_id: space.id,
            session_id: session.id,
            run_id: RunId::new(uuid::Uuid::new_v4()),
            user_id: Some(user.id),
            agent_id: None,
            computer_id: None,
            workspace_root: None,
            permission_mode: "request".to_owned(),
        };
        let output = registry
            .execute(
                &context,
                "schedule_task",
                json!({
                    "name": "Friday review",
                    "prompt": "Review the week and suggest next steps",
                    "schedule_kind": "weekly",
                    "timezone": "Asia/Shanghai",
                    "run_time": "17:00",
                    "weekdays": [5]
                }),
            )
            .await
            .expect("create scheduled task");
        let result: Value = serde_json::from_str(&output.content).expect("parse tool output");
        assert_eq!(result["name"], json!("Friday review"));
        assert_eq!(result["schedule_kind"], json!("weekly"));
        assert_eq!(result["project_id"], json!(project.id));
        assert!(result["next_run_at"].as_str().is_some());
        let task_id = result["id"].as_str().unwrap().to_owned();

        let output = registry
            .execute(&context, "list_tasks", json!({}))
            .await
            .expect("list scheduled tasks");
        let listed: Value = serde_json::from_str(&output.content).unwrap();
        assert_eq!(listed["tasks"].as_array().unwrap().len(), 1);
        assert_eq!(listed["tasks"][0]["id"], json!(task_id));

        let output = registry
            .execute(
                &context,
                "manage_task",
                json!({"task_id": task_id, "action": "pause"}),
            )
            .await
            .expect("pause scheduled task");
        let paused: Value = serde_json::from_str(&output.content).unwrap();
        assert_eq!(paused["task"]["enabled"], json!(false));

        let output = registry
            .execute(
                &context,
                "manage_task",
                json!({
                    "task_id": task_id,
                    "action": "update",
                    "name": "Midweek review",
                    "run_time": "18:30",
                    "weekdays": [1, 3]
                }),
            )
            .await
            .expect("update scheduled task");
        let updated: Value = serde_json::from_str(&output.content).unwrap();
        assert_eq!(updated["task"]["name"], json!("Midweek review"));
        assert_eq!(updated["task"]["run_time"], json!("18:30"));
        assert_eq!(updated["task"]["weekdays"], json!([1, 3]));

        let output = registry
            .execute(
                &context,
                "manage_task",
                json!({"task_id": task_id, "action": "resume"}),
            )
            .await
            .expect("resume scheduled task");
        let resumed: Value = serde_json::from_str(&output.content).unwrap();
        assert_eq!(resumed["task"]["enabled"], json!(true));

        let output = registry
            .execute(
                &context,
                "manage_task",
                json!({"task_id": task_id, "action": "run_now"}),
            )
            .await
            .expect("run scheduled task now");
        let triggered: Value = serde_json::from_str(&output.content).unwrap();
        assert!(triggered["task"]["next_run_at"].as_str().is_some());

        let output = registry
            .execute(
                &context,
                "manage_task",
                json!({"task_id": task_id, "action": "delete"}),
            )
            .await
            .expect("delete scheduled task");
        let deleted: Value = serde_json::from_str(&output.content).unwrap();
        assert_eq!(deleted["deleted"], json!(true));

        let mut tx = store.begin_tenant(tenant).await.expect("begin tenant");
        let rows = tasks::list(&mut tx, space.id).await.expect("list tasks");
        assert!(rows.is_empty());
    }
}
