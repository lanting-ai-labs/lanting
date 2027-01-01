//! Database-backed resolution of exact model references.
//!
//! Gateway requests and worker executions share this module so an identifier
//! such as `credential:<uuid>:gpt-4o` has one permission, decryption and
//! provider-construction path.

use std::fmt;
use std::sync::Arc;

use lanting_provider::{
    ModelCapabilities, ModelProvider, ModelReference, ModelRole, build_provider_with_capabilities,
    parse_model_reference,
};
use lanting_store::crypto::Cipher;
use lanting_store::{Store, StoreError, credentials, model_configs, space_config};
use lanting_types::{SpaceId, TenantId, UserId};
use serde::Deserialize;

/// A fully resolved provider and the upstream model identifier.
#[derive(Clone)]
pub struct ResolvedModel {
    /// Exact selector that produced this model.
    pub reference: ModelReference,
    /// Constructed provider adapter.
    pub provider: Arc<dyn ModelProvider>,
    /// Canonical provider identifier.
    pub provider_name: String,
    /// Endpoint used by the adapter.
    pub base_url: String,
    /// Capabilities applied to the model.
    pub capabilities: ModelCapabilities,
}

impl fmt::Debug for ResolvedModel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ResolvedModel")
            .field("reference", &self.reference)
            .field("provider_name", &self.provider_name)
            .field("base_url", &self.base_url)
            .field("capabilities", &self.capabilities)
            .finish_non_exhaustive()
    }
}

/// Stable failure categories returned to API clients.
#[derive(Debug, thiserror::Error)]
pub enum ModelResolutionError {
    /// No workspace default exists for the requested capability.
    #[error("no {role} model is configured for this workspace")]
    Required {
        /// Capability whose default was missing.
        role: ModelRole,
    },
    /// A stored reference is malformed, revoked or outside the workspace.
    #[error("{0}")]
    Unavailable(String),
    /// The master key or encrypted token could not be opened.
    #[error("{0}")]
    Credential(String),
    /// A store operation failed.
    #[error(transparent)]
    Store(#[from] StoreError),
}

impl ModelResolutionError {
    /// Stable API error code.
    pub const fn code(&self) -> &'static str {
        match self {
            Self::Required { .. } => "model_configuration_required",
            Self::Unavailable(_) | Self::Store(_) => "model_configuration_unavailable",
            Self::Credential(_) => "model_credential_unavailable",
        }
    }
}

/// Shared resolver over the encrypted model configuration tables.
#[derive(Clone)]
pub struct ModelResolver {
    store: Store,
    cipher: Option<Cipher>,
}

#[derive(Deserialize)]
struct StoredModel {
    id: String,
    #[serde(default = "default_roles")]
    roles: Vec<ModelRole>,
    #[serde(default)]
    capabilities: ModelCapabilities,
}

fn default_roles() -> Vec<ModelRole> {
    vec![ModelRole::Chat]
}

impl ModelResolver {
    /// Creates a resolver using the deployment master key when available.
    pub fn new(store: Store, cipher: Option<Cipher>) -> Self {
        Self { store, cipher }
    }

    /// Resolves an exact selector for a concrete workspace capability.
    pub async fn resolve_reference(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        actor_user_id: Option<UserId>,
        selector: &str,
        role: ModelRole,
    ) -> Result<ResolvedModel, ModelResolutionError> {
        let reference = parse_model_reference(selector).ok_or_else(|| {
            ModelResolutionError::Unavailable(format!(
                "model reference {selector:?} is not a configured model selector"
            ))
        })?;
        let service_id = match &reference {
            ModelReference::Config { id, .. } | ModelReference::Credential { id, .. } => *id,
        };
        if let Some(secret) = self
            .store
            .get_model_service_secret(tenant_id, space_id, actor_user_id, service_id)
            .await?
        {
            if secret.scope == "personal"
                && (actor_user_id.is_none()
                    || secret.user_id != actor_user_id.map(|id| id.into_inner()))
            {
                return Err(ModelResolutionError::Unavailable(
                    "personal model services are only available to their owner".to_owned(),
                ));
            }
            if role != ModelRole::Chat && secret.scope == "personal" {
                return Err(ModelResolutionError::Unavailable(
                    "shared capabilities require a team or platform model service".to_owned(),
                ));
            }
            let (_model_id, configured_capabilities) = match &reference {
                ModelReference::Config { model, .. } => {
                    let models: Vec<StoredModel> =
                        serde_json::from_value(secret.models.clone()).unwrap_or_default();
                    let configured =
                        models
                            .iter()
                            .find(|entry| entry.id == *model)
                            .ok_or_else(|| {
                                ModelResolutionError::Unavailable(format!(
                                    "model {model:?} is not present in model service"
                                ))
                            })?;
                    if !configured.roles.contains(&role) {
                        return Err(ModelResolutionError::Unavailable(format!(
                            "model {model:?} is not enabled for {}",
                            role.as_str()
                        )));
                    }
                    (model.clone(), configured.capabilities)
                }
                ModelReference::Credential { model, .. } => (
                    model.clone(),
                    lanting_provider::capabilities_for(&secret.provider, model),
                ),
            };
            let cipher = self.cipher.as_ref().ok_or_else(|| {
                ModelResolutionError::Credential(
                    "model service requires LANTING_MASTER_KEY".to_owned(),
                )
            })?;
            let plaintext = cipher
                .decrypt(&secret.ciphertext, &secret.nonce)
                .map_err(|err| ModelResolutionError::Credential(err.to_string()))?;
            let token = String::from_utf8(plaintext).map_err(|_| {
                ModelResolutionError::Credential(
                    "decrypted model service token is not UTF-8".to_owned(),
                )
            })?;
            let provider = build_provider_with_capabilities(
                &secret.provider,
                token,
                (!secret.base_url.trim().is_empty()).then_some(secret.base_url.clone()),
                Some(configured_capabilities),
            )
            .map_err(|err| ModelResolutionError::Unavailable(err.to_string()))?;
            return Ok(ResolvedModel {
                reference,
                provider,
                provider_name: secret.provider,
                base_url: secret.base_url,
                capabilities: configured_capabilities,
            });
        }
        let mut tx = self.store.begin_tenant(tenant_id).await?;
        let (provider_name, base_url, token, capabilities) = match &reference {
            ModelReference::Config { id, model } => {
                let secret = model_configs::get_secret(&mut tx, *id).await?;
                let accessible =
                    model_configs::is_accessible(&mut tx, *id, space_id, actor_user_id).await?;
                if !accessible {
                    return Err(ModelResolutionError::Unavailable(
                        "model configuration is not accessible in this workspace".to_owned(),
                    ));
                }
                if secret.row.scope == "personal"
                    && (actor_user_id.is_none() || secret.row.user_id != actor_user_id)
                {
                    return Err(ModelResolutionError::Unavailable(
                        "personal model configurations are only available to their owner"
                            .to_owned(),
                    ));
                }
                if role != ModelRole::Chat && secret.row.scope != "team" {
                    return Err(ModelResolutionError::Unavailable(
                        "shared capabilities require a team model configuration".to_owned(),
                    ));
                }
                let models: Vec<StoredModel> =
                    serde_json::from_value(secret.row.models.clone()).unwrap_or_default();
                let configured =
                    models
                        .iter()
                        .find(|entry| entry.id == *model)
                        .ok_or_else(|| {
                            ModelResolutionError::Unavailable(format!(
                                "model {model:?} is not present in configuration {}",
                                secret.row.name
                            ))
                        })?;
                if !configured.roles.contains(&role) {
                    return Err(ModelResolutionError::Unavailable(format!(
                        "model {model:?} is not enabled for {}",
                        role.as_str()
                    )));
                }
                let cipher = self.cipher.as_ref().ok_or_else(|| {
                    ModelResolutionError::Credential(
                        "model configuration requires LANTING_MASTER_KEY".to_owned(),
                    )
                })?;
                let plaintext = cipher
                    .decrypt(&secret.ciphertext, &secret.nonce)
                    .map_err(|err| ModelResolutionError::Credential(err.to_string()))?;
                let token = String::from_utf8(plaintext).map_err(|_| {
                    ModelResolutionError::Credential(
                        "decrypted model configuration token is not UTF-8".to_owned(),
                    )
                })?;
                (
                    secret.row.provider,
                    secret.row.base_url,
                    token,
                    configured.capabilities,
                )
            }
            ModelReference::Credential { id, .. } => {
                let secret = credentials::get_ciphertext(&mut tx, *id).await?;
                let effective_spaces =
                    model_configs::effective_space_ids(&mut tx, space_id).await?;
                if !effective_spaces.contains(&secret.space_id) {
                    return Err(ModelResolutionError::Unavailable(
                        "provider credential is not accessible in this workspace".to_owned(),
                    ));
                }
                let cipher = self.cipher.as_ref().ok_or_else(|| {
                    ModelResolutionError::Credential(
                        "provider credential requires LANTING_MASTER_KEY".to_owned(),
                    )
                })?;
                let plaintext = cipher
                    .decrypt(&secret.ciphertext, &secret.nonce)
                    .map_err(|err| ModelResolutionError::Credential(err.to_string()))?;
                let token = String::from_utf8(plaintext).map_err(|_| {
                    ModelResolutionError::Credential(
                        "decrypted provider credential is not UTF-8".to_owned(),
                    )
                })?;
                let provider = lanting_provider::canonical_provider_name(&secret.provider);
                let capabilities = lanting_provider::capabilities_for(&provider, reference.model());
                (
                    provider,
                    default_base_url(&secret.provider, &secret.base_url),
                    token,
                    capabilities,
                )
            }
        };
        tx.commit().await?;
        let provider = build_provider_with_capabilities(
            &provider_name,
            token,
            (!base_url.trim().is_empty()).then_some(base_url.clone()),
            Some(capabilities),
        )
        .map_err(|err| ModelResolutionError::Unavailable(err.to_string()))?;
        Ok(ResolvedModel {
            reference,
            provider,
            provider_name,
            base_url,
            capabilities,
        })
    }

    /// Resolves the workspace default for one capability.
    pub async fn resolve_role(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        actor_user_id: Option<UserId>,
        role: ModelRole,
    ) -> Result<ResolvedModel, ModelResolutionError> {
        let mut tx = self.store.begin_tenant(tenant_id).await?;
        let settings = space_config::effective_space_settings(&mut tx, space_id).await?;
        tx.commit().await?;
        let selector = match role {
            ModelRole::Chat => settings.default_model,
            ModelRole::Embedding => settings.embedding_model,
            ModelRole::Speech => settings.speech_model,
            ModelRole::Transcription => settings.transcription_model,
        }
        .filter(|value| !value.trim().is_empty())
        .ok_or(ModelResolutionError::Required { role })?;
        self.resolve_reference(tenant_id, space_id, actor_user_id, &selector, role)
            .await
    }
}

fn default_base_url(provider: &str, configured: &str) -> String {
    if !configured.trim().is_empty() {
        return configured.trim_end_matches('/').to_owned();
    }
    match lanting_provider::canonical_provider_name(provider).as_str() {
        "openai" => "https://api.openai.com/v1".to_owned(),
        "anthropic" => "https://api.anthropic.com".to_owned(),
        "gemini" => "https://generativelanguage.googleapis.com".to_owned(),
        _ => String::new(),
    }
}
