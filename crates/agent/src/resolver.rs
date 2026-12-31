//! Per-run model provider resolution.

use std::sync::Arc;

use async_trait::async_trait;
use lanting_provider::ModelProvider;
use lanting_types::{SpaceId, TenantId, UserId};

/// Resolves the provider adapter and credentials for one run.
///
/// Production workers use this to select the adapter from the run's model and
/// to decrypt the newest live space-scoped BYOK credential. Tests can omit the
/// resolver and keep injecting a fixed provider through [`RunExecutor::new`].
///
/// [`RunExecutor::new`]: crate::RunExecutor::new
#[async_trait]
pub trait ModelProviderResolver: Send + Sync {
    /// Returns a provider ready to serve `model` for one space.
    async fn resolve(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        actor_user_id: Option<UserId>,
        model: &str,
    ) -> Result<Arc<dyn ModelProvider>, String>;

    /// Resolves the workspace embedding model for memory operations.
    async fn resolve_embedding(
        &self,
        _tenant_id: TenantId,
        _space_id: SpaceId,
        _actor_user_id: Option<UserId>,
    ) -> Result<(Arc<dyn ModelProvider>, String), String> {
        Err("model_configuration_unavailable: no embedding resolver is installed".to_owned())
    }
}
