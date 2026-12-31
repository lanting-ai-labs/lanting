//! Exact references to model configuration stored by the platform.

use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// The runtime capability a configured model is selected for.
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum ModelRole {
    /// Conversational runs, agents and scheduled tasks.
    #[default]
    Chat,
    /// Knowledge and memory embeddings.
    Embedding,
    /// Speech synthesis.
    Speech,
    /// Audio transcription.
    Transcription,
}

impl ModelRole {
    /// Stable identifier used in API errors and model metadata.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Chat => "chat",
            Self::Embedding => "embedding",
            Self::Speech => "speech",
            Self::Transcription => "transcription",
        }
    }
}

impl std::fmt::Display for ModelRole {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// A model identifier paired with the database resource that supplies it.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum ModelReference {
    /// A team or personal model configuration.
    Config {
        /// Configuration identifier.
        id: Uuid,
        /// Upstream model identifier.
        model: String,
    },
    /// A workspace platform provider credential.
    Credential {
        /// Credential identifier.
        id: Uuid,
        /// Upstream model identifier.
        model: String,
    },
}

/// Database resource kind behind an exact model reference.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ModelReferenceKind {
    /// Model configuration.
    Config,
    /// Platform provider credential.
    Credential,
}

impl ModelReference {
    /// Parses the exact selector form persisted by the platform.
    pub fn parse(raw: &str) -> Option<Self> {
        let raw = raw.trim();
        let (kind, rest) = raw.split_once(':')?;
        let (id, model) = rest.split_once(':')?;
        if model.is_empty() {
            return None;
        }
        let id = Uuid::parse_str(id).ok()?;
        match kind {
            "config" => Some(Self::Config {
                id,
                model: model.to_owned(),
            }),
            "credential" => Some(Self::Credential {
                id,
                model: model.to_owned(),
            }),
            _ => None,
        }
    }

    /// Canonical selector stored in workspace defaults and run rows.
    pub fn selector(&self) -> String {
        match self {
            Self::Config { id, model } => format!("config:{id}:{model}"),
            Self::Credential { id, model } => format!("credential:{id}:{model}"),
        }
    }

    /// Resource identifier, independent of its kind.
    pub const fn id(&self) -> Uuid {
        match self {
            Self::Config { id, .. } | Self::Credential { id, .. } => *id,
        }
    }

    /// Upstream model identifier.
    pub fn model(&self) -> &str {
        match self {
            Self::Config { model, .. } | Self::Credential { model, .. } => model,
        }
    }

    /// Resource kind behind this reference.
    pub const fn kind(&self) -> ModelReferenceKind {
        match self {
            Self::Config { .. } => ModelReferenceKind::Config,
            Self::Credential { .. } => ModelReferenceKind::Credential,
        }
    }
}

/// Parses a persisted exact model reference.
pub fn parse_model_reference(raw: &str) -> Option<ModelReference> {
    ModelReference::parse(raw)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exact_references_round_trip_models_with_colons() {
        let id = Uuid::new_v4();
        for reference in [
            ModelReference::Config {
                id,
                model: "llama3.1:8b".to_owned(),
            },
            ModelReference::Credential {
                id,
                model: "text-embedding-3-small".to_owned(),
            },
        ] {
            assert_eq!(
                ModelReference::parse(&reference.selector()),
                Some(reference)
            );
        }
    }

    #[test]
    fn implicit_provider_selectors_are_not_exact_references() {
        assert!(ModelReference::parse("openai:gpt-4o").is_none());
        assert!(ModelReference::parse("config:not-a-uuid:model").is_none());
    }
}
