//! Provider construction and caching.
//!
//! [`build_provider`] is the single place that knows which adapter serves which
//! provider name; [`ProviderRegistry`] caches the constructed instances so a
//! process keeps one HTTP client (and one connection pool) per provider.

use std::collections::HashMap;
use std::fmt;
use std::sync::{Arc, RwLock};

use crate::anthropic::AnthropicProvider;
use crate::gemini::GeminiProvider;
use crate::openai::OpenAiProvider;
use crate::openai_compat::{CapabilitiesProfile, OpenAiCompatProvider};
use crate::{ModelCapabilities, ModelProvider, ProviderError};

/// Canonical provider identifiers accepted by [`build_provider`].
pub const SUPPORTED_PROVIDERS: [&str; 4] = ["openai", "anthropic", "gemini", "openai-compat"];

/// Builds the adapter for `provider`.
///
/// | `provider` | adapter | default `base_url` |
/// | --- | --- | --- |
/// | `openai` | [`OpenAiProvider`] | `https://api.openai.com/v1` |
/// | `anthropic` (alias `claude`) | [`AnthropicProvider`] | `https://api.anthropic.com` |
/// | `gemini` (alias `google`) | [`GeminiProvider`] | `https://generativelanguage.googleapis.com` |
/// | `openai-compat` (aliases `compat`, `openai-compatible`) | [`OpenAiCompatProvider`] | required |
///
/// Any other name yields [`ProviderError::Unsupported`], and so does
/// `openai-compat` without a `base_url` (there is no sensible default gateway).
/// Provider names are matched case-insensitively.
pub fn build_provider(
    provider: &str,
    api_key: String,
    base_url: Option<String>,
) -> Result<Arc<dyn ModelProvider>, ProviderError> {
    build_provider_with_capabilities(provider, api_key, base_url, None)
}

/// Builds the adapter for `provider` with optional model capability overrides.
///
/// `openai-compat` uses the supplied capabilities verbatim; other providers
/// keep their built-in capability lookup.
pub fn build_provider_with_capabilities(
    provider: &str,
    api_key: String,
    base_url: Option<String>,
    capabilities: Option<ModelCapabilities>,
) -> Result<Arc<dyn ModelProvider>, ProviderError> {
    let name = canonical_provider_name(provider);
    let base_url = base_url.unwrap_or_default();

    match name.as_str() {
        "openai" => Ok(Arc::new(OpenAiProvider::new(api_key, base_url))),
        "anthropic" => Ok(Arc::new(AnthropicProvider::new(api_key, base_url))),
        "gemini" => Ok(Arc::new(GeminiProvider::new(api_key, base_url))),
        "openai-compat" => {
            if base_url.trim().is_empty() {
                return Err(ProviderError::Unsupported(
                    "openai-compat requires a base_url".to_owned(),
                ));
            }
            let profile = capabilities
                .map(CapabilitiesProfile::Custom)
                .unwrap_or(CapabilitiesProfile::Generic);
            Ok(Arc::new(OpenAiCompatProvider::new(
                api_key, base_url, profile,
            )))
        }
        other => Err(ProviderError::Unsupported(format!(
            "unknown provider {other:?}"
        ))),
    }
}

/// Maps aliases onto the canonical provider name used as the cache key.
pub fn canonical_provider_name(provider: &str) -> String {
    let name = provider.trim().to_ascii_lowercase();
    match name.as_str() {
        "claude" => "anthropic".to_owned(),
        "google" => "gemini".to_owned(),
        "openai_compat" | "openai-compatible" | "compat" => "openai-compat".to_owned(),
        other => other.to_owned(),
    }
}

/// Caches constructed providers by provider name.
///
/// The cache key is the canonical provider name only — credentials and base
/// URLs are not part of the key, so a process that talks to several accounts
/// or gateways builds one registry per credential set.
#[derive(Default)]
pub struct ProviderRegistry {
    providers: RwLock<HashMap<String, Arc<dyn ModelProvider>>>,
}

impl fmt::Debug for ProviderRegistry {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let guard = self
            .providers
            .read()
            .expect("provider registry lock poisoned");
        let mut names: Vec<&str> = guard.keys().map(String::as_str).collect();
        names.sort_unstable();
        f.debug_struct("ProviderRegistry")
            .field("providers", &names)
            .finish()
    }
}

impl ProviderRegistry {
    /// Creates an empty registry.
    pub fn new() -> Self {
        Self::default()
    }

    /// Returns the cached adapter for `provider`, building it on first use.
    ///
    /// A failed build is never cached, so a missing `base_url` or an unknown
    /// provider can be retried once the configuration is fixed.
    pub fn get_or_build(
        &self,
        provider: &str,
        api_key: String,
        base_url: Option<String>,
    ) -> Result<Arc<dyn ModelProvider>, ProviderError> {
        let key = canonical_provider_name(provider);
        if let Some(existing) = self.get(&key) {
            return Ok(existing);
        }

        let built = build_provider(&key, api_key, base_url)?;
        // Another thread may have won the race; keep the first instance so
        // every caller shares the same client.
        let mut guard = self
            .providers
            .write()
            .expect("provider registry lock poisoned");
        Ok(guard.entry(key).or_insert(built).clone())
    }

    /// Returns the cached adapter for `provider`, if it has been built.
    pub fn get(&self, provider: &str) -> Option<Arc<dyn ModelProvider>> {
        let key = canonical_provider_name(provider);
        self.providers
            .read()
            .expect("provider registry lock poisoned")
            .get(&key)
            .cloned()
    }

    /// Inserts an already constructed adapter, returning the previous one.
    pub fn insert(
        &self,
        provider: &str,
        instance: Arc<dyn ModelProvider>,
    ) -> Option<Arc<dyn ModelProvider>> {
        let key = canonical_provider_name(provider);
        self.providers
            .write()
            .expect("provider registry lock poisoned")
            .insert(key, instance)
    }

    /// Number of cached adapters.
    pub fn len(&self) -> usize {
        self.providers
            .read()
            .expect("provider registry lock poisoned")
            .len()
    }

    /// Whether the registry is empty.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Drops every cached adapter.
    pub fn clear(&self) {
        self.providers
            .write()
            .expect("provider registry lock poisoned")
            .clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_every_supported_provider() {
        let cases = [
            ("openai", None, "openai"),
            ("anthropic", None, "anthropic"),
            ("gemini", None, "gemini"),
            (
                "openai-compat",
                Some("https://gateway.invalid/v1"),
                "openai-compat",
            ),
        ];
        for (provider, base_url, expected_name) in cases {
            let built = build_provider(
                provider,
                "sk-test-0000".to_owned(),
                base_url.map(str::to_owned),
            )
            .unwrap_or_else(|err| panic!("{provider} builds: {err}"));
            assert_eq!(built.name(), expected_name);
        }
    }

    #[test]
    fn aliases_resolve_to_the_canonical_provider() {
        let cases = [
            ("claude", "anthropic"),
            ("Claude", "anthropic"),
            ("google", "gemini"),
            ("compat", "openai-compat"),
            ("openai-compatible", "openai-compat"),
            ("OPENAI", "openai"),
        ];
        for (alias, expected_name) in cases {
            let base_url =
                (expected_name == "openai-compat").then(|| "https://gateway.invalid/v1".to_owned());
            let built = build_provider(alias, "sk-test-0000".to_owned(), base_url)
                .unwrap_or_else(|err| panic!("{alias} builds: {err}"));
            assert_eq!(built.name(), expected_name, "alias {alias}");
        }
    }

    #[test]
    fn unknown_provider_is_unsupported() {
        match build_provider("mystery", "sk-test-0000".to_owned(), None) {
            Err(ProviderError::Unsupported(message)) => {
                assert!(message.contains("mystery"), "{message}");
            }
            Err(other) => panic!("expected unsupported error, got {other:?}"),
            Ok(_) => panic!("expected unsupported error"),
        }
    }

    #[test]
    fn compat_requires_a_base_url() {
        for base_url in [None, Some(String::new()), Some("   ".to_owned())] {
            match build_provider("openai-compat", "sk-test-0000".to_owned(), base_url) {
                Err(ProviderError::Unsupported(message)) => {
                    assert!(message.contains("base_url"), "{message}");
                }
                Err(other) => panic!("expected unsupported error, got {other:?}"),
                Ok(_) => panic!("expected unsupported error"),
            }
        }
    }

    #[test]
    fn registry_caches_instances_by_provider_name() {
        let registry = ProviderRegistry::new();
        assert!(registry.is_empty());

        let first = registry
            .get_or_build("openai", "sk-test-0000".to_owned(), None)
            .expect("openai builds");
        let second = registry
            .get_or_build(
                "openai",
                "sk-test-other".to_owned(),
                Some("https://ignored.invalid".to_owned()),
            )
            .expect("cached");
        assert!(
            Arc::ptr_eq(&first, &second),
            "the cached instance is reused"
        );
        assert_eq!(registry.len(), 1);

        let anthropic = registry
            .get_or_build("claude", "sk-test-0000".to_owned(), None)
            .expect("anthropic builds");
        assert_eq!(anthropic.name(), "anthropic");
        assert_eq!(registry.len(), 2);
        assert!(registry.get("anthropic").is_some());
        assert!(registry.get("openai").is_some());
        assert!(registry.get("gemini").is_none());
    }

    #[test]
    fn registry_does_not_cache_failures() {
        let registry = ProviderRegistry::new();
        assert!(
            registry
                .get_or_build("mystery", "sk-test-0000".to_owned(), None)
                .is_err()
        );
        assert!(
            registry
                .get_or_build("openai-compat", "sk-test-0000".to_owned(), None)
                .is_err()
        );
        assert!(registry.is_empty(), "failed builds must not be cached");

        // Once the configuration is fixed the same key builds.
        let built = registry
            .get_or_build(
                "openai-compat",
                "sk-test-0000".to_owned(),
                Some("https://gateway.invalid/v1".to_owned()),
            )
            .expect("compat builds with a base_url");
        assert_eq!(built.name(), "openai-compat");
        assert_eq!(registry.len(), 1);
    }

    #[test]
    fn registry_supports_insert_clear_and_debug() {
        let registry = ProviderRegistry::new();
        let provider = build_provider("gemini", "test-key".to_owned(), None).unwrap();
        assert!(registry.insert("google", provider.clone()).is_none());
        assert!(registry.insert("gemini", provider.clone()).is_some());
        assert_eq!(registry.len(), 1);

        let rendered = format!("{registry:?}");
        assert!(rendered.contains("gemini"), "{rendered}");

        registry.clear();
        assert!(registry.is_empty());
        assert!(registry.get("gemini").is_none());
    }

    #[test]
    fn custom_capabilities_override_the_openai_compat_profile() {
        let capabilities = ModelCapabilities {
            tools: true,
            vision: true,
            reasoning: true,
            prompt_cache: true,
            max_context_tokens: 128_000,
            max_output_tokens: 8_192,
        };
        let provider = build_provider_with_capabilities(
            "openai-compat",
            "sk-test-0000".to_owned(),
            Some("https://gateway.invalid/v1".to_owned()),
            Some(capabilities),
        )
        .expect("compat provider builds with custom capabilities");
        assert_eq!(provider.capabilities("any-model"), capabilities);
    }
}
