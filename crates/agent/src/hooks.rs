//! Lifecycle hook extension point for managed MCP hooks.

use async_trait::async_trait;
use lanting_store::{AgentId, ComputerId};
use lanting_types::{RunId, SessionId, SpaceId, TenantId, UserId};
use serde_json::Value;

/// Lifecycle events supported by managed MCP hooks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HookEvent {
    /// A new run/session starts.
    SessionStart,
    /// The user prompt is about to be submitted to the model.
    UserPromptSubmit,
    /// A tool call is about to execute.
    PreToolUse,
    /// A tool call has completed.
    PostToolUse,
    /// The assistant turn is about to finish.
    Stop,
}

impl HookEvent {
    /// Stable event name used in persistence and hook payloads.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::SessionStart => "SessionStart",
            Self::UserPromptSubmit => "UserPromptSubmit",
            Self::PreToolUse => "PreToolUse",
            Self::PostToolUse => "PostToolUse",
            Self::Stop => "Stop",
        }
    }
}

/// Input passed to hooks for one run event.
#[derive(Clone, Debug)]
pub struct HookContext {
    /// Run tenant.
    pub tenant_id: TenantId,
    /// Run space.
    pub space_id: SpaceId,
    /// Current session.
    pub session_id: SessionId,
    /// Current run.
    pub run_id: RunId,
    /// User who initiated the run.
    pub user_id: Option<UserId>,
    /// Selected Agent, when any.
    pub agent_id: Option<AgentId>,
    /// Attached cloud computer, when any.
    pub computer_id: Option<ComputerId>,
    /// Active model slug.
    pub model: String,
    /// Lifecycle event.
    pub event: HookEvent,
    /// Prompt for `UserPromptSubmit`.
    pub prompt: Option<String>,
    /// Tool name for tool hooks.
    pub tool_name: Option<String>,
    /// Tool call identifier for tool hooks.
    pub tool_call_id: Option<String>,
    /// Tool arguments for tool hooks.
    pub tool_input: Option<Value>,
    /// Tool result for `PostToolUse`.
    pub tool_response: Option<Value>,
    /// Latest assistant text for `Stop`.
    pub last_assistant_message: Option<String>,
    /// Whether a Stop hook already continued this turn.
    pub stop_hook_active: bool,
}

/// Aggregated output of all matching hooks for one event.
#[derive(Clone, Debug, Default)]
pub struct HookResult {
    /// Whether the event is explicitly blocked/denied.
    pub blocked: bool,
    /// Whether a hook requested normal processing to stop (`continue: false`).
    pub stop: bool,
    /// Blocking or stop reason.
    pub reason: Option<String>,
    /// Additional developer context appended to the next model request.
    pub additional_context: Vec<String>,
    /// Rewritten tool arguments for `PreToolUse`.
    pub updated_input: Option<Value>,
    /// Warnings surfaced by hooks.
    pub system_messages: Vec<String>,
    /// Non-blocking hook failures for logging/audit.
    pub failures: Vec<String>,
}

impl HookResult {
    /// Merges another hook result into this one, preserving explicit blocks.
    pub fn merge(&mut self, other: Self) {
        self.blocked |= other.blocked;
        self.stop |= other.stop;
        if self.reason.is_none() {
            self.reason = other.reason;
        }
        self.additional_context.extend(other.additional_context);
        if self.updated_input.is_none() {
            self.updated_input = other.updated_input;
        }
        self.system_messages.extend(other.system_messages);
        self.failures.extend(other.failures);
    }
}

/// Executes matching managed hooks for one lifecycle event.
#[async_trait]
pub trait HookExecutor: Send + Sync {
    /// Runs every hook matching `context.event`.
    async fn run(&self, context: HookContext) -> HookResult;
}

/// Hook executor used when no managed hooks are configured.
#[derive(Default)]
pub struct NoHooks;

#[async_trait]
impl HookExecutor for NoHooks {
    async fn run(&self, _context: HookContext) -> HookResult {
        HookResult::default()
    }
}
