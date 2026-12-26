//! Per-run model provider resolution.

use std::sync::Arc;

use async_trait::async_trait;
use lanting_provider::ModelProvider;
use lanting_types::{SpaceId, TenantId};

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
        model: &str,
    ) -> Result<Arc<dyn ModelProvider>, String>;
}
