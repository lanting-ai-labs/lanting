//! Repository guidance discovered for one run.

use async_trait::async_trait;
use lanting_types::{ProjectId, SessionId, SpaceId, TenantId, UserId};

/// Identifiers available when loading repository guidance for a run.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProjectDocContext {
    /// Tenant running the agent.
    pub tenant_id: TenantId,
    /// Space containing the session.
    pub space_id: SpaceId,
    /// User on whose behalf the run executes.
    pub user_id: Option<UserId>,
    /// Session being continued.
    pub session_id: SessionId,
    /// Project attached to the session, when any.
    pub project_id: Option<ProjectId>,
    /// Optional local project workspace selected by the desktop client.
    pub workspace_root: Option<String>,
}

/// One non-empty repository instruction file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProjectDoc {
    /// Workspace-relative source path shown to the model.
    pub path: String,
    /// Markdown guidance.
    pub content: String,
}

/// Loads repository instructions before the first model request.
#[async_trait]
pub trait ProjectDocProvider: Send + Sync {
    /// Returns at most one root-level instruction file in precedence order.
    async fn load(&self, context: &ProjectDocContext) -> Result<Vec<ProjectDoc>, String>;
}

/// Provider used when repository guidance is not configured.
#[derive(Clone, Copy, Debug, Default)]
pub struct NoProjectDocs;

#[async_trait]
impl ProjectDocProvider for NoProjectDocs {
    async fn load(&self, _context: &ProjectDocContext) -> Result<Vec<ProjectDoc>, String> {
        Ok(Vec::new())
    }
}
