//! Storage seam of the run executor.
//!
//! [`RunStorage`] is the small set of operations the executor needs. The
//! production implementation, [`PgRunStorage`], goes through
//! [`lanting_store::Store::begin_tenant`] for every call, so every statement runs
//! inside a transaction pinned to the tenant of the run. The trait exists so
//! the executor's event sequence can be tested with an in-memory double
//! instead of a database.

use std::sync::Arc;

use crate::resolver::ModelProviderResolver;
use async_trait::async_trait;
use lanting_store::{
    AgentId, ApprovalStatus, MessageRow, Store, StoreError, agents, approvals, integrations,
    memories, messages, projects, runs, sessions, users,
};
use lanting_types::{
    EventSeq, MessageId, Part, ProjectId, Role, RunEventKind, RunId, RunStatus, SessionId, SpaceId,
    TenantId, UserId,
};
use serde_json::Value;

pub use lanting_store::messages::HistoryMessage;

/// The run row fields the executor needs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RunRecord {
    /// Space the run belongs to.
    pub space_id: SpaceId,
    /// Session the run belongs to.
    pub session_id: SessionId,
    /// Project attached to the session, when any.
    pub project_id: Option<ProjectId>,
    /// Current session title; empty means the assistant may generate one.
    pub session_title: String,
    /// Parent run, when this is a spawned teammate.
    pub parent_run_id: Option<RunId>,
    /// User on whose behalf the run executes.
    pub user_id: Option<UserId>,
    /// Model the run executes against.
    pub model: String,
    /// Current lifecycle state.
    pub status: RunStatus,
    /// Provider adapter selected for this execution (runtime only).
    pub provider: Option<String>,
    /// Hard budget limits stored as JSON.
    pub budget: Value,
    /// Instructions inherited from the session's project.
    pub project_instructions: String,
    /// Instructions applied to every run in the workspace.
    pub workspace_instructions: String,
    /// Per-user custom instructions stored in `users.preferences`.
    pub custom_instructions: String,
    /// Preferred name used when addressing the user.
    pub preferred_name: String,
    /// User occupation or role for personalized responses.
    pub occupation: String,
    /// Free-form background the user wants the assistant to know.
    pub about_user: String,
    /// Per-user response style stored in `users.preferences`.
    pub response_style: String,
    /// Whether the user allows saved long-term memories to be recalled.
    pub reference_saved_memories: bool,
    /// Whether the assistant may save new long-term memories automatically.
    pub save_memories: bool,
    /// Whether the user allows other conversations to be referenced.
    pub reference_chat_history: bool,
    /// Temporary sessions are excluded from long-term memory and summaries.
    pub temporary: bool,
    /// Rolling summary of earlier turns in this session.
    pub summary: Option<String>,
    /// Number of oldest session messages already folded into `summary`.
    pub summary_covered_messages: usize,
    /// Attached agent definition, when this is a teammate run.
    pub agent: Option<RunAgentRecord>,
    /// Identifier of the attached Agent, when any.
    pub agent_id: Option<AgentId>,
}

/// Agent definition fields needed by the run loop.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RunAgentRecord {
    /// Agent name.
    pub name: String,
    /// Short role label.
    pub role: String,
    /// System prompt.
    pub system_prompt: String,
    /// Tool allowlist.
    pub tools: Vec<String>,
    /// Skill allowlist.
    pub skills: Vec<String>,
}

/// One durable approval request.
#[derive(Clone, Debug, PartialEq)]
pub struct ApprovalRecord {
    /// Approval identifier.
    pub id: lanting_store::ApprovalId,
    /// Tool call identifier.
    pub tool_call_id: String,
    /// Current status.
    pub status: ApprovalStatus,
}

/// Fields required to create an approval.
#[derive(Clone, Debug)]
pub struct NewApprovalRecord {
    /// Space of the run.
    pub space_id: SpaceId,
    /// Tool call identifier.
    pub tool_call_id: String,
    /// Tool name.
    pub tool_name: String,
    /// Tool arguments.
    pub args: Value,
}

/// The message fields the executor needs when rebuilding a conversation.
#[derive(Clone, Debug, PartialEq)]
pub struct StoredMessage {
    /// Author role.
    pub role: Role,
    /// Ordered content parts.
    pub parts: Vec<Part>,
    /// Run that produced the message, when known.
    pub run_id: Option<RunId>,
}

impl From<MessageRow> for StoredMessage {
    fn from(row: MessageRow) -> Self {
        Self {
            role: row.role,
            parts: row.parts,
            run_id: row.run_id,
        }
    }
}

/// The assistant message the executor writes when a run completes.
#[derive(Clone, Debug, PartialEq)]
pub struct NewAssistantMessage {
    /// Session the message belongs to.
    pub session_id: SessionId,
    /// Run that produced the message.
    pub run_id: RunId,
    /// Folded content parts.
    pub parts: Vec<Part>,
}

/// The token usage of one finished run, as the executor reports it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewUsageRecord {
    /// Session the run belonged to.
    pub session_id: SessionId,
    /// Run the usage is accounted for.
    pub run_id: RunId,
    /// Provider adapter that served the run.
    pub provider: String,
    /// Model the run executed against.
    pub model: String,
    /// Prompt tokens consumed (`0` when the provider reported no usage).
    pub input_tokens: u32,
    /// Completion tokens produced (`0` when the provider reported no usage).
    pub output_tokens: u32,
}

/// Everything the executor reads or writes.
#[async_trait]
pub trait RunStorage: Send + Sync {
    /// Loads the run being executed.
    async fn load_run(&self, tenant_id: TenantId, run_id: RunId) -> Result<RunRecord, StoreError>;

    /// Loads the messages of `session_id`, oldest first.
    async fn load_messages(
        &self,
        tenant_id: TenantId,
        session_id: SessionId,
        offset: usize,
    ) -> Result<Vec<StoredMessage>, StoreError>;

    /// Moves the run to `status`, recording `error` when given.
    async fn set_status(
        &self,
        tenant_id: TenantId,
        run_id: RunId,
        status: RunStatus,
        error: Option<Value>,
    ) -> Result<(), StoreError>;

    /// Appends `kinds` to the run's event log and returns their sequence
    /// numbers, in order.
    async fn append_events(
        &self,
        tenant_id: TenantId,
        run_id: RunId,
        kinds: &[RunEventKind],
    ) -> Result<Vec<EventSeq>, StoreError>;

    /// Stores the assistant message of a completed run.
    async fn insert_message(
        &self,
        tenant_id: TenantId,
        message: NewAssistantMessage,
    ) -> Result<MessageId, StoreError>;

    /// Records the token usage of a finished run in `usage_records`.
    async fn insert_usage(
        &self,
        tenant_id: TenantId,
        usage: NewUsageRecord,
    ) -> Result<(), StoreError>;

    /// Creates a pending approval for a tool call.
    async fn create_approval(
        &self,
        tenant_id: TenantId,
        run_id: RunId,
        approval: NewApprovalRecord,
    ) -> Result<ApprovalRecord, StoreError>;

    /// Reads the current decision for one tool call.
    async fn approval_status(
        &self,
        tenant_id: TenantId,
        run_id: RunId,
        tool_call_id: &str,
    ) -> Result<Option<ApprovalStatus>, StoreError>;

    /// Recalls memories for prompt injection.
    async fn load_memories(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        user_id: Option<UserId>,
        query: &str,
    ) -> Result<Vec<String>, StoreError>;

    /// Recalls relevant messages from other conversations in the same space.
    async fn load_chat_history(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        exclude_session_id: SessionId,
        query: &str,
    ) -> Result<Vec<HistoryMessage>, StoreError>;

    /// Stores one automatically extracted memory.
    async fn insert_memory(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        session_id: SessionId,
        user_id: Option<UserId>,
        content: &str,
    ) -> Result<(), StoreError>;

    /// Sets the session title only when it is still empty.
    async fn set_session_title_if_empty(
        &self,
        tenant_id: TenantId,
        session_id: SessionId,
        title: &str,
    ) -> Result<bool, StoreError>;
}

/// [`RunStorage`] backed by PostgreSQL.
#[derive(Clone)]
pub struct PgRunStorage {
    store: Store,
    provider_resolver: Option<Arc<dyn ModelProviderResolver>>,
}

impl PgRunStorage {
    /// Wraps a [`Store`]; cloning the handle is cheap.
    pub fn new(store: Store) -> Self {
        Self {
            store,
            provider_resolver: None,
        }
    }

    /// Uses the shared model resolver for memory embeddings.
    pub fn with_provider_resolver(mut self, resolver: Arc<dyn ModelProviderResolver>) -> Self {
        self.provider_resolver = Some(resolver);
        self
    }
}

#[async_trait]
impl RunStorage for PgRunStorage {
    async fn load_run(&self, tenant_id: TenantId, run_id: RunId) -> Result<RunRecord, StoreError> {
        let mut tx = self.store.begin_tenant(tenant_id).await?;
        let row = runs::get(&mut tx, run_id).await?;
        let session = sessions::get(&mut tx, row.session_id).await?;
        let project_instructions = match session.project_id {
            Some(project_id) => {
                let project = projects::get(&mut tx, project_id).await?;
                match project.repository_url {
                    Some(url) if project.instructions.trim().is_empty() => {
                        format!("Repository URL: {url}")
                    }
                    Some(url) => {
                        format!("{}\n\nRepository URL: {url}", project.instructions)
                    }
                    None => project.instructions,
                }
            }
            None => String::new(),
        };
        let workspace_instructions = integrations::get_space_settings(&mut tx, row.space_id)
            .await?
            .workspace_instructions;
        let run_user_id = row.created_by_user_id.or(session.created_by_user_id);
        let (
            preferred_name,
            occupation,
            about_user,
            custom_instructions,
            response_style,
            reference_saved_memories,
            save_memories,
            reference_chat_history,
        ) = match run_user_id {
            Some(user_id) => {
                let user = users::get(&mut tx, user_id).await?;
                let preferences = user.preferences;
                let nickname = preference_line_limited(&preferences, "nickname", 80);
                let preferred_name = if nickname.is_empty() {
                    normalize_line(&user.display_name, 80)
                } else {
                    nickname
                };
                (
                    preferred_name,
                    preference_line_limited(&preferences, "occupation", 120),
                    preference_text_limited(&preferences, "about_user", 2000),
                    preference_text_limited(&preferences, "custom_instructions", 4000),
                    preference_text(&preferences, "response_style").to_ascii_lowercase(),
                    preference_bool(&preferences, "reference_saved_memories"),
                    preference_bool(&preferences, "save_memories"),
                    preference_bool(&preferences, "reference_chat_history"),
                )
            }
            None => (
                String::new(),
                String::new(),
                String::new(),
                String::new(),
                String::new(),
                true,
                true,
                true,
            ),
        };
        let summary_row = integrations::get_summary(&mut tx, row.session_id)
            .await?
            .filter(|_| !session.temporary);
        let summary_covered_messages = summary_row
            .as_ref()
            .map(|row| usize::try_from(row.covered_messages.max(0)).unwrap_or_default())
            .unwrap_or_default();
        let summary = summary_row.map(|row| row.summary);
        let agent = match row.agent_id {
            Some(agent_id) => {
                let agent = agents::get(&mut tx, agent_id).await?;
                Some(RunAgentRecord {
                    name: agent.name,
                    role: agent.role,
                    system_prompt: agent.system_prompt,
                    tools: agent.tools,
                    skills: agent.skills,
                })
            }
            None => None,
        };
        tx.commit().await?;

        Ok(RunRecord {
            space_id: row.space_id,
            session_id: row.session_id,
            project_id: session.project_id,
            session_title: session.title,
            parent_run_id: row.parent_run_id,
            user_id: run_user_id,
            model: row.model,
            status: row.status,
            provider: None,
            budget: row.budget,
            project_instructions,
            workspace_instructions,
            preferred_name,
            occupation,
            about_user,
            custom_instructions,
            response_style,
            reference_saved_memories,
            save_memories,
            reference_chat_history,
            temporary: session.temporary,
            summary,
            summary_covered_messages,
            agent,
            agent_id: row.agent_id,
        })
    }

    async fn load_messages(
        &self,
        tenant_id: TenantId,
        session_id: SessionId,
        offset: usize,
    ) -> Result<Vec<StoredMessage>, StoreError> {
        let mut tx = self.store.begin_tenant(tenant_id).await?;
        let rows = messages::list_after_count_by_session(
            &mut tx,
            session_id,
            i64::try_from(offset).unwrap_or(i64::MAX),
            messages::MAX_LIST_LIMIT,
        )
        .await?;
        tx.commit().await?;

        Ok(rows.into_iter().map(StoredMessage::from).collect())
    }

    async fn set_status(
        &self,
        tenant_id: TenantId,
        run_id: RunId,
        status: RunStatus,
        error: Option<Value>,
    ) -> Result<(), StoreError> {
        let mut tx = self.store.begin_tenant(tenant_id).await?;
        runs::set_status(&mut tx, run_id, status, error).await?;
        tx.commit().await?;

        Ok(())
    }

    async fn append_events(
        &self,
        tenant_id: TenantId,
        run_id: RunId,
        kinds: &[RunEventKind],
    ) -> Result<Vec<EventSeq>, StoreError> {
        let mut tx = self.store.begin_tenant(tenant_id).await?;
        let mut seqs = Vec::with_capacity(kinds.len());
        for kind in kinds {
            seqs.push(runs::append_event(&mut tx, run_id, kind).await?);
        }
        tx.commit().await?;

        Ok(seqs)
    }

    async fn insert_message(
        &self,
        tenant_id: TenantId,
        message: NewAssistantMessage,
    ) -> Result<MessageId, StoreError> {
        let mut tx = self.store.begin_tenant(tenant_id).await?;
        let row = messages::insert(
            &mut tx,
            messages::NewMessage {
                session_id: message.session_id,
                role: Role::Assistant,
                parts: &message.parts,
                run_id: Some(message.run_id),
            },
        )
        .await?;
        tx.commit().await?;

        Ok(row.id)
    }

    async fn insert_usage(
        &self,
        tenant_id: TenantId,
        usage: NewUsageRecord,
    ) -> Result<(), StoreError> {
        let mut tx = self.store.begin_tenant(tenant_id).await?;
        lanting_store::usage::insert(
            &mut tx,
            lanting_store::usage::NewUsage {
                session_id: usage.session_id,
                run_id: usage.run_id,
                provider: &usage.provider,
                model: &usage.model,
                input_tokens: usage.input_tokens,
                output_tokens: usage.output_tokens,
            },
        )
        .await?;
        tx.commit().await?;

        Ok(())
    }

    async fn create_approval(
        &self,
        tenant_id: TenantId,
        run_id: RunId,
        approval: NewApprovalRecord,
    ) -> Result<ApprovalRecord, StoreError> {
        let mut tx = self.store.begin_tenant(tenant_id).await?;
        let row = approvals::create_pending(
            &mut tx,
            approvals::NewApproval {
                space_id: approval.space_id,
                run_id,
                tool_call_id: approval.tool_call_id,
                tool_name: approval.tool_name,
                args: approval.args,
            },
        )
        .await?;
        tx.commit().await?;
        Ok(ApprovalRecord {
            id: row.id,
            tool_call_id: row.tool_call_id,
            status: row.status,
        })
    }

    async fn approval_status(
        &self,
        tenant_id: TenantId,
        run_id: RunId,
        tool_call_id: &str,
    ) -> Result<Option<ApprovalStatus>, StoreError> {
        let mut tx = self.store.begin_tenant(tenant_id).await?;
        let status = approvals::status_for_call(&mut tx, run_id, tool_call_id).await?;
        tx.commit().await?;
        Ok(status)
    }

    async fn load_memories(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        user_id: Option<UserId>,
        query: &str,
    ) -> Result<Vec<String>, StoreError> {
        let embedding = query_embedding(
            self.provider_resolver.as_ref(),
            tenant_id,
            space_id,
            user_id,
            query,
        )
        .await;
        let mut tx = self.store.begin_tenant(tenant_id).await?;
        let rows = memories::recall_for_query(&mut tx, space_id, user_id, embedding.as_deref(), 20)
            .await?;
        tx.commit().await?;
        Ok(rows)
    }

    async fn load_chat_history(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        exclude_session_id: SessionId,
        query: &str,
    ) -> Result<Vec<HistoryMessage>, StoreError> {
        let mut tx = self.store.begin_tenant(tenant_id).await?;
        let rows =
            messages::search_history(&mut tx, space_id, exclude_session_id, query, 5).await?;
        tx.commit().await?;
        Ok(rows)
    }

    async fn insert_memory(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        session_id: SessionId,
        user_id: Option<UserId>,
        content: &str,
    ) -> Result<(), StoreError> {
        let mut tx = self.store.begin_tenant(tenant_id).await?;
        let embedding = query_embedding(
            self.provider_resolver.as_ref(),
            tenant_id,
            space_id,
            user_id,
            content,
        )
        .await;
        memories::create_extracted(
            &mut tx,
            space_id,
            user_id,
            Some(session_id),
            None,
            content,
            embedding.as_deref(),
        )
        .await?;
        tx.commit().await?;
        Ok(())
    }

    async fn set_session_title_if_empty(
        &self,
        tenant_id: TenantId,
        session_id: SessionId,
        title: &str,
    ) -> Result<bool, StoreError> {
        let mut tx = self.store.begin_tenant(tenant_id).await?;
        let updated = sessions::set_title_if_empty(&mut tx, session_id, title)
            .await?
            .is_some();
        tx.commit().await?;
        Ok(updated)
    }
}

async fn query_embedding(
    resolver: Option<&Arc<dyn ModelProviderResolver>>,
    tenant_id: TenantId,
    space_id: SpaceId,
    user_id: Option<UserId>,
    text: &str,
) -> Option<Vec<f32>> {
    let (provider, model) = resolver?
        .resolve_embedding(tenant_id, space_id, user_id)
        .await
        .ok()?;
    let mut vectors = provider
        .embed(lanting_provider::EmbedRequest {
            model,
            input: vec![text.to_owned()],
        })
        .await
        .ok()?;
    vectors
        .drain(..)
        .next()
        .filter(|vector| vector.len() == lanting_knowledge::SCHEMA_EMBEDDING_DIM)
}

fn preference_bool(preferences: &Value, key: &str) -> bool {
    preferences
        .get(key)
        .and_then(Value::as_bool)
        .unwrap_or(true)
}

fn preference_text(preferences: &Value, key: &str) -> String {
    preferences
        .get(key)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .trim()
        .to_owned()
}

fn preference_text_limited(preferences: &Value, key: &str, max_chars: usize) -> String {
    truncate_chars(&preference_text(preferences, key), max_chars)
}

fn preference_line_limited(preferences: &Value, key: &str, max_chars: usize) -> String {
    normalize_line(&preference_text(preferences, key), max_chars)
}

fn truncate_chars(value: &str, max_chars: usize) -> String {
    value.chars().take(max_chars).collect()
}

fn normalize_line(value: &str, max_chars: usize) -> String {
    let normalized = value.split_whitespace().collect::<Vec<_>>().join(" ");
    truncate_chars(&normalized, max_chars)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn reference_preferences_default_to_enabled() {
        let preferences = json!({"reference_saved_memories": false, "save_memories": false});
        assert!(!preference_bool(&preferences, "reference_saved_memories"));
        assert!(!preference_bool(&preferences, "save_memories"));
        assert!(preference_bool(&preferences, "reference_chat_history"));
        assert!(preference_bool(&json!({}), "reference_saved_memories"));
        assert!(preference_bool(&json!({}), "save_memories"));
        assert!(preference_bool(
            &json!({"reference_chat_history": "invalid"}),
            "reference_chat_history"
        ));
    }

    #[test]
    fn text_preferences_are_trimmed_and_ignore_wrong_types() {
        let preferences = json!({
            "response_style": "  efficient  ",
            "custom_instructions": 42,
            "nickname": "  Ada\nLovelace  ",
            "occupation": "  Researcher\tLead  ",
            "about_user": "Builds developer tools",
        });
        assert_eq!(preference_text(&preferences, "response_style"), "efficient");
        assert_eq!(preference_text(&preferences, "custom_instructions"), "");
        assert_eq!(
            preference_line_limited(&preferences, "nickname", 80),
            "Ada Lovelace"
        );
        assert_eq!(
            preference_line_limited(&preferences, "occupation", 120),
            "Researcher Lead"
        );
        assert_eq!(
            preference_text_limited(&preferences, "about_user", 2000),
            "Builds developer tools"
        );
        assert_eq!(preference_text(&preferences, "missing"), "");
        assert_eq!(
            preference_line_limited(&json!({"nickname": "Ada"}), "nickname", 2),
            "Ad"
        );
    }
}
