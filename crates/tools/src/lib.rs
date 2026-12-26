//! Built-in tool abstraction, approval policy and remote-computer tools.

use std::collections::HashMap;
use std::sync::Arc;

use async_trait::async_trait;
use lanting_computerd::ops::{ExecRequest, FsWriteRequest};
use lanting_knowledge::{SCHEMA_EMBEDDING_DIM, embedding_model, hybrid_search};
use lanting_provider::{EmbedRequest, ModelProvider, ToolSpec};
use lanting_skills::SkillRegistry;
use lanting_store::ComputerId;
use lanting_store::{Store, agents, messages, runs};
use lanting_types::{RunId, SessionId, SpaceId, TenantId};
use serde_json::{Value, json};
use thiserror::Error;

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

/// Per-run execution context passed to tools.
#[derive(Clone, Copy, Debug)]
pub struct ToolContext {
    /// Tenant of the run.
    pub tenant_id: TenantId,
    /// Space of the run.
    pub space_id: SpaceId,
    /// Session of the run.
    pub session_id: SessionId,
    /// Current run.
    pub run_id: RunId,
    /// Optional cloud computer attached to the run.
    pub computer_id: Option<ComputerId>,
}

/// Result returned to the model and persisted as a `tool_result`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ToolOutput {
    /// Text returned to the model.
    pub content: String,
    /// Whether execution failed.
    pub is_error: bool,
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
    #[error("no cloud computer is attached to this run")]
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
        self = self.register(Arc::new(ComputerFsTool::new(template)));
        self
    }

    /// Registers the progressive-disclosure `skill_load` tool.
    pub fn with_skills(mut self, registry: Arc<SkillRegistry>) -> Self {
        self = self.register(Arc::new(SkillLoadTool::new(registry)));
        self
    }

    /// Registers `spawn_agent` and `handoff` backed by the run store.
    pub fn with_team_tools(mut self, store: Store) -> Self {
        self = self.register(Arc::new(TeamTool::new(store.clone(), false)));
        self = self.register(Arc::new(TeamTool::new(store, true)));
        self
    }

    /// Registers the hybrid-retrieval `search_knowledge` tool.
    pub fn with_knowledge_search(
        mut self,
        store: Store,
        embedder: Option<Arc<dyn ModelProvider>>,
    ) -> Self {
        self = self.register(Arc::new(KnowledgeSearchTool::new(store, embedder)));
        self
    }
}

struct KnowledgeSearchTool {
    store: Store,
    embedder: Option<Arc<dyn ModelProvider>>,
}

impl KnowledgeSearchTool {
    fn new(store: Store, embedder: Option<Arc<dyn ModelProvider>>) -> Self {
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
        let collection_id = args
            .get("collection_id")
            .and_then(Value::as_str)
            .and_then(|value| value.parse().ok());
        let top_k = args
            .get("top_k")
            .and_then(Value::as_i64)
            .unwrap_or(lanting_knowledge::DEFAULT_TOP_K)
            .clamp(1, lanting_knowledge::MAX_TOP_K);

        let embedding = match &self.embedder {
            Some(provider) => provider
                .embed(EmbedRequest {
                    model: embedding_model(),
                    input: vec![query.to_owned()],
                })
                .await
                .ok()
                .and_then(|mut vectors| vectors.pop())
                .filter(|vector| vector.len() == SCHEMA_EMBEDDING_DIM),
            None => None,
        };

        let mut tx = self
            .store
            .begin_tenant(ctx.tenant_id)
            .await
            .map_err(|err| ToolError::Daemon(err.to_string()))?;
        let hits = hybrid_search(
            &mut tx,
            ctx.space_id,
            query,
            embedding.as_deref(),
            collection_id,
            top_k,
        )
        .await
        .map_err(|err| ToolError::Daemon(err.to_string()))?;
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
        })
    }
}

struct TeamTool {
    store: Store,
    handoff: bool,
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
        })
    }
}

fn inherit_budget(parent: Value, child: Value) -> Value {
    let mut merged = child.as_object().cloned().unwrap_or_default();
    let Some(parent) = parent.as_object() else {
        return Value::Object(merged);
    };
    for key in [
        "max_steps",
        "max_tokens",
        "max_wall_time_secs",
        "max_tool_calls",
    ] {
        if let Some(parent_limit) = parent.get(key).and_then(Value::as_u64) {
            let limit = merged
                .get(key)
                .and_then(Value::as_u64)
                .map_or(parent_limit, |child_limit| child_limit.min(parent_limit));
            merged.insert(key.to_owned(), Value::from(limit));
        }
    }
    Value::Object(merged)
}

struct SkillLoadTool {
    registry: Arc<SkillRegistry>,
}

impl SkillLoadTool {
    fn new(registry: Arc<SkillRegistry>) -> Self {
        Self { registry }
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

    async fn execute(&self, _ctx: &ToolContext, args: Value) -> Result<ToolOutput, ToolError> {
        let name = args
            .get("name")
            .and_then(Value::as_str)
            .ok_or_else(|| ToolError::InvalidArguments("name is required".to_owned()))?;
        let skill = self
            .registry
            .load(name)
            .ok_or_else(|| ToolError::InvalidArguments(format!("unknown skill: {name}")))?;
        Ok(ToolOutput {
            content: format!(
                "{}\n\nscripts={:?}\nassets={:?}\nui_package={:?}",
                skill.body,
                skill.metadata.scripts,
                skill.metadata.assets,
                skill.metadata.ui_package
            ),
            is_error: false,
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

struct ComputerExecTool {
    client: reqwest::Client,
    template: String,
}

impl ComputerExecTool {
    fn new(template: String) -> Self {
        Self {
            client: reqwest::Client::new(),
            template,
        }
    }
}

#[async_trait]
impl Tool for ComputerExecTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "computer_exec".to_owned(),
            description: "Run a shell command in the attached cloud computer workspace".to_owned(),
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
        let request: ExecRequest = serde_json::from_value(args)
            .map_err(|err| ToolError::InvalidArguments(err.to_string()))?;
        let computer = ctx.computer_id.ok_or(ToolError::NoComputer)?;
        let base = self
            .template
            .replace("{computer_id}", &computer.to_string());
        let result = self
            .client
            .post(format!("{}/exec", base.trim_end_matches('/')))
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
            client: reqwest::Client::new(),
            template,
        }
    }
}

#[async_trait]
impl Tool for ComputerFsTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "computer_fs".to_owned(),
            description: "List, read, or write files in the attached cloud computer workspace"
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
        let computer = ctx.computer_id.ok_or(ToolError::NoComputer)?;
        let base = self
            .template
            .replace("{computer_id}", &computer.to_string());
        let base = base.trim_end_matches('/');
        let content = match action {
            "list" => self
                .client
                .get(format!("{base}/fs"))
                .query(&[("path", path)])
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
                .query(&[("path", path)])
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
                    .json(&FsWriteRequest {
                        path: path.to_owned(),
                        content: content.to_owned(),
                    })
                    .send()
                    .await
                    .and_then(reqwest::Response::error_for_status)
                    .map_err(|err| ToolError::Daemon(err.to_string()))?;
                format!("wrote {}", path)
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
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registry_exposes_sorted_specs_and_policies() {
        let registry = ToolRegistry::new().with_computer_tools("http://127.0.0.1:7777");
        let names: Vec<_> = registry.specs().into_iter().map(|s| s.name).collect();
        assert_eq!(names, vec!["computer_exec", "computer_fs"]);
        assert_eq!(registry.approval("computer_exec"), ApprovalPolicy::Ask);
        assert_eq!(registry.approval("unknown"), ApprovalPolicy::Deny);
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
                    computer_id: None,
                },
                "skill_load",
                json!({"name": "demo"}),
            )
            .await
            .unwrap();
        assert!(output.content.contains("Full body"));
    }
}
