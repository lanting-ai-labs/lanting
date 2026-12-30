//! Capability matrix: what each known model can do.
//!
//! [`capabilities_for`] is the single lookup the adapters and the gateway use.
//! Values follow the vendors' published documentation where it is stable;
//! numbers carrying the marker `估算，需按厂商文档复核` are best-effort estimates
//! and must be re-checked against the vendor documentation before they are
//! relied on for context budgeting or billing.
//!
//! Unknown models and unknown providers always fall back to
//! [`ModelCapabilities::conservative`], so the runtime never sends a feature the
//! upstream may reject.

use serde::{Deserialize, Serialize};

use crate::ModelCapabilities;

/// Environment variable listing extra models as a JSON array.
///
/// Each entry is `{ "provider": "openai-compat", "id": "...",
/// "display_name": "...", "capabilities": { ... } }`; `display_name` and
/// `capabilities` are optional. The provider must be one of the built-in
/// provider names or aliases.
pub const ENV_EXTRA_MODELS: &str = "LANTING_EXTRA_MODELS";

/// One model advertised by [`known_models`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelInfo {
    /// Model identifier as it must be sent upstream.
    pub id: String,
    /// Provider name understood by [`crate::registry::build_provider`].
    pub provider: String,
    /// Human readable label for model pickers.
    pub display_name: String,
    /// Capabilities reported for this model.
    pub capabilities: ModelCapabilities,
}

/// Returns the capabilities of `model` as served by `provider`.
///
/// `provider` is one of `openai`, `anthropic` (`claude`), `gemini` (`google`)
/// or `openai-compat` (any OpenAI compatible gateway, including OpenRouter,
/// vLLM and Ollama); anything else yields the conservative default.
pub fn capabilities_for(provider: &str, model: &str) -> ModelCapabilities {
    if let Some(provider) = canonical_provider(provider)
        && let Some(extra) = extra_models_from_env()
            .into_iter()
            .find(|entry| entry.provider == provider && entry.id == model.trim())
    {
        return extra.capabilities;
    }
    base_capabilities_for(provider, model)
}

fn base_capabilities_for(provider: &str, model: &str) -> ModelCapabilities {
    let provider = provider.trim().to_ascii_lowercase();
    let model = normalize_model_id(model);

    match provider.as_str() {
        "openai" => openai_family(&model).unwrap_or_else(ModelCapabilities::conservative),
        "anthropic" | "claude" => {
            anthropic_family(&model).unwrap_or_else(ModelCapabilities::conservative)
        }
        "gemini" | "google" => {
            gemini_family(&model).unwrap_or_else(ModelCapabilities::conservative)
        }
        "openai-compat" | "openai_compat" | "openai-compatible" | "compat" => {
            open_weight_family(&model)
                .or_else(|| known_family(&model))
                .unwrap_or_else(ModelCapabilities::conservative)
        }
        _ => ModelCapabilities::conservative(),
    }
}

/// Lists the models the gateway may advertise through `GET /models`.
///
/// Every entry's [`ModelInfo::capabilities`] is exactly what
/// [`capabilities_for`] returns for its `(provider, id)` pair.
pub fn known_models() -> Vec<ModelInfo> {
    let mut models: Vec<ModelInfo> = KNOWN_MODELS
        .iter()
        .map(|(provider, id, display_name)| ModelInfo {
            id: (*id).to_owned(),
            provider: (*provider).to_owned(),
            display_name: (*display_name).to_owned(),
            capabilities: capabilities_for(provider, id),
        })
        .collect();
    for extra in extra_models_from_env() {
        if !models
            .iter()
            .any(|model| model.provider == extra.provider && model.id == extra.id)
        {
            models.push(extra);
        }
    }
    models
}

#[derive(Debug, Deserialize)]
struct ExtraModelSpec {
    provider: String,
    id: String,
    #[serde(default)]
    display_name: Option<String>,
    #[serde(default)]
    capabilities: Option<ExtraCapabilities>,
}

#[derive(Debug, Default, Deserialize)]
struct ExtraCapabilities {
    tools: Option<bool>,
    vision: Option<bool>,
    reasoning: Option<bool>,
    prompt_cache: Option<bool>,
    max_context_tokens: Option<u32>,
    max_output_tokens: Option<u32>,
}

fn extra_models_from_env() -> Vec<ModelInfo> {
    let Some(raw) = std::env::var(ENV_EXTRA_MODELS)
        .ok()
        .filter(|value| !value.trim().is_empty())
    else {
        return Vec::new();
    };
    parse_extra_models(&raw)
}

fn parse_extra_models(raw: &str) -> Vec<ModelInfo> {
    let specs: Vec<ExtraModelSpec> = serde_json::from_str(raw).unwrap_or_default();
    let mut models = Vec::new();
    for spec in specs {
        let Some(provider) = canonical_provider(&spec.provider) else {
            continue;
        };
        let id = spec.id.trim();
        if id.is_empty() || id.chars().count() > 256 || id.chars().any(char::is_control) {
            continue;
        }
        let mut capabilities = base_capabilities_for(provider, id);
        if let Some(patch) = spec.capabilities {
            if let Some(value) = patch.tools {
                capabilities.tools = value;
            }
            if let Some(value) = patch.vision {
                capabilities.vision = value;
            }
            if let Some(value) = patch.reasoning {
                capabilities.reasoning = value;
            }
            if let Some(value) = patch.prompt_cache {
                capabilities.prompt_cache = value;
            }
            if let Some(value) = patch.max_context_tokens.filter(|value| *value > 0) {
                capabilities.max_context_tokens = value;
            }
            if let Some(value) = patch.max_output_tokens.filter(|value| *value > 0) {
                capabilities.max_output_tokens = value;
            }
        }
        if capabilities.max_output_tokens > capabilities.max_context_tokens {
            capabilities.max_output_tokens = capabilities.max_context_tokens;
        }
        let display_name = spec
            .display_name
            .map(|value| value.trim().to_owned())
            .filter(|value| !value.is_empty())
            .unwrap_or_else(|| id.to_owned());
        models.push(ModelInfo {
            id: id.to_owned(),
            provider: provider.to_owned(),
            display_name,
            capabilities,
        });
    }
    models
}

const KNOWN_MODELS: &[(&str, &str, &str)] = &[
    ("openai", "gpt-4o", "GPT-4o"),
    ("openai", "gpt-4o-mini", "GPT-4o mini"),
    ("openai", "gpt-4.1", "GPT-4.1"),
    ("openai", "gpt-4.1-mini", "GPT-4.1 mini"),
    ("openai", "gpt-5", "GPT-5"),
    ("openai", "gpt-5-mini", "GPT-5 mini"),
    ("openai", "gpt-5.1", "GPT-5.1"),
    ("openai", "o3", "o3"),
    ("openai", "o3-pro", "o3 pro"),
    ("openai", "o4-mini", "o4-mini"),
    ("anthropic", "claude-sonnet-4-5", "Claude Sonnet 4.5"),
    ("anthropic", "claude-opus-4-1", "Claude Opus 4.1"),
    ("anthropic", "claude-haiku-4-5", "Claude Haiku 4.5"),
    ("anthropic", "claude-3-5-haiku-latest", "Claude 3.5 Haiku"),
    ("gemini", "gemini-2.5-pro", "Gemini 2.5 Pro"),
    ("gemini", "gemini-2.5-flash", "Gemini 2.5 Flash"),
    ("gemini", "gemini-2.0-flash", "Gemini 2.0 Flash"),
    ("openai-compat", "llama3.1:8b", "Llama 3.1 8B (local)"),
    ("openai-compat", "qwen2.5:7b", "Qwen 2.5 7B (local)"),
    ("openai-compat", "deepseek-chat", "DeepSeek Chat"),
    ("openai-compat", "deepseek-reasoner", "DeepSeek Reasoner"),
];

/// Resolves the provider that serves a model identifier.
///
/// Accepts a plain model id, or an explicit `<provider>:<model>` selector when
/// the prefix names a supported provider. Model tags such as
/// `llama3.1:8b` remain intact because `llama3.1` is not a provider name.
pub fn provider_for_model(model: &str) -> Option<&'static str> {
    let model = model.trim();
    if let Some((provider, _)) = split_model_selector(model) {
        return Some(provider);
    }
    if let Some(provider) = KNOWN_MODELS
        .iter()
        .find(|(_, id, _)| *id == model)
        .map(|(provider, _, _)| *provider)
    {
        return Some(provider);
    }
    extra_models_from_env()
        .into_iter()
        .find(|entry| entry.id == model)
        .and_then(|entry| canonical_provider(&entry.provider))
}

/// Returns the model identifier sent to the upstream adapter.
///
/// An explicit `<provider>:<model>` selector is stripped after its prefix is
/// recognised. Ollama-style tags such as `llama3.1:8b` stay intact because
/// `llama3.1` is not a provider name.
pub fn upstream_model_id(model: &str) -> &str {
    let model = model.trim();
    if let Some((_, model_id)) = parse_model_config_selector(model) {
        return model_id;
    }
    split_model_selector(model)
        .map(|(_, model_id)| model_id)
        .unwrap_or(model)
}

/// Builds a selector that routes a model through a stored model configuration.
pub fn model_config_selector(config_id: &str, model_id: &str) -> String {
    format!("config:{config_id}:{model_id}")
}

/// Splits `config:<uuid>:<model>` into its configuration id and model id.
pub fn parse_model_config_selector(model: &str) -> Option<(&str, &str)> {
    let rest = model.trim().strip_prefix("config:")?;
    let (config_id, model_id) = rest.split_once(':')?;
    (!config_id.is_empty() && !model_id.is_empty()).then_some((config_id, model_id))
}

fn split_model_selector(model: &str) -> Option<(&'static str, &str)> {
    let (prefix, rest) = model.split_once(':')?;
    let provider = canonical_provider(prefix)?;
    (!rest.is_empty()).then_some((provider, rest))
}

fn canonical_provider(provider: &str) -> Option<&'static str> {
    match provider.trim().to_ascii_lowercase().as_str() {
        "openai" => Some("openai"),
        "anthropic" | "claude" => Some("anthropic"),
        "gemini" | "google" => Some("gemini"),
        "openai-compat" | "openai_compat" | "openai-compatible" | "compat" => Some("openai-compat"),
        _ => None,
    }
}

/// Normalises a model id for family matching.
///
/// Lower cases, strips a vendor prefix (`anthropic/claude-sonnet-4-5` as used
/// by OpenRouter) and a tag suffix (`llama3.1:8b` as used by Ollama).
fn normalize_model_id(model: &str) -> String {
    let lower = model.trim().to_ascii_lowercase();
    let without_vendor = lower.rsplit('/').next().unwrap_or(lower.as_str());
    let without_tag = without_vendor.split(':').next().unwrap_or(without_vendor);
    without_tag.to_owned()
}

/// Matches a model id against every family table, for gateways that proxy
/// several vendors behind one OpenAI compatible endpoint.
fn known_family(name: &str) -> Option<ModelCapabilities> {
    openai_family(name)
        .or_else(|| anthropic_family(name))
        .or_else(|| gemini_family(name))
}

fn openai_family(name: &str) -> Option<ModelCapabilities> {
    if name.starts_with("o1") || name.starts_with("o3") || name.starts_with("o4") {
        // The mini checkpoints (`o1-mini`, `o3-mini`) are text-only; the full
        // `o1` / `o3` / `o4` checkpoints accept images.
        let vision = !(name.starts_with("o1-mini") || name.starts_with("o3-mini"));
        return Some(ModelCapabilities {
            tools: true,
            vision,
            reasoning: true,
            prompt_cache: true,
            max_context_tokens: 200_000,
            max_output_tokens: 100_000,
        });
    }
    if name.contains("gpt-5") {
        return Some(ModelCapabilities {
            tools: true,
            vision: true,
            reasoning: true,
            prompt_cache: true,
            max_context_tokens: 400_000,
            max_output_tokens: 128_000,
        });
    }
    if name.contains("gpt-4.1") {
        return Some(ModelCapabilities {
            tools: true,
            vision: true,
            reasoning: false,
            prompt_cache: true,
            // 1,047,576 documented; rounded down on purpose.
            max_context_tokens: 1_000_000,
            max_output_tokens: 32_768,
        });
    }
    if name.contains("gpt-4o") {
        return Some(ModelCapabilities {
            tools: true,
            vision: true,
            reasoning: false,
            prompt_cache: true,
            max_context_tokens: 128_000,
            max_output_tokens: 16_384,
        });
    }
    if name.contains("gpt-4-turbo") {
        return Some(ModelCapabilities {
            tools: true,
            vision: true,
            reasoning: false,
            prompt_cache: true,
            max_context_tokens: 128_000,
            max_output_tokens: 4_096,
        });
    }
    if name.contains("gpt-3.5") {
        return Some(ModelCapabilities {
            tools: true,
            vision: false,
            reasoning: false,
            prompt_cache: false,
            max_context_tokens: 16_385,
            max_output_tokens: 4_096,
        });
    }
    None
}

fn anthropic_family(name: &str) -> Option<ModelCapabilities> {
    if !name.contains("claude") {
        return None;
    }

    // 200k context is the documented limit of every Claude 3 and Claude 4
    // model; all of them accept images and expose prompt caching hints.
    let claude = |reasoning: bool, max_output_tokens: u32| ModelCapabilities {
        tools: true,
        vision: true,
        reasoning,
        prompt_cache: true,
        max_context_tokens: 200_000,
        max_output_tokens,
    };

    if name.contains("opus-4") {
        // 估算，需按厂商文档复核：Opus 4.1 的输出上限为 32k，Opus 4.5 提到 64k。
        return Some(claude(true, 32_000));
    }
    if name.contains("sonnet-4") {
        return Some(claude(true, 64_000));
    }
    if name.contains("haiku-4") {
        // 估算，需按厂商文档复核：Haiku 4.5 的输出上限为 64k。
        return Some(claude(true, 32_000));
    }
    if name.contains("3-7-sonnet") {
        return Some(claude(true, 64_000));
    }
    if name.contains("3-5-sonnet") || name.contains("3-5-haiku") {
        return Some(claude(false, 8_192));
    }
    if name.contains("3-opus") || name.contains("3-haiku") {
        return Some(claude(false, 4_096));
    }
    // Any other Claude id: keep the family defaults but do not claim reasoning.
    Some(claude(false, 4_096))
}

fn gemini_family(name: &str) -> Option<ModelCapabilities> {
    if !name.contains("gemini") {
        return None;
    }

    if name.contains("2.5-pro") {
        return Some(ModelCapabilities {
            tools: true,
            vision: true,
            reasoning: true,
            prompt_cache: true,
            max_context_tokens: 1_048_576,
            max_output_tokens: 65_536,
        });
    }
    if name.contains("2.5-flash") {
        // 估算，需按厂商文档复核：2.5 Flash 的思考预算默认关闭，但模型可以输出
        // thought parts，因此这里把 reasoning 记为 true。
        return Some(ModelCapabilities {
            tools: true,
            vision: true,
            reasoning: true,
            prompt_cache: true,
            max_context_tokens: 1_048_576,
            max_output_tokens: 65_536,
        });
    }
    if name.contains("2.0-flash") {
        return Some(ModelCapabilities {
            tools: true,
            vision: true,
            reasoning: false,
            prompt_cache: true,
            max_context_tokens: 1_048_576,
            max_output_tokens: 8_192,
        });
    }
    if name.contains("1.5-pro") {
        return Some(ModelCapabilities {
            tools: true,
            vision: true,
            reasoning: false,
            prompt_cache: true,
            max_context_tokens: 2_097_152,
            max_output_tokens: 8_192,
        });
    }
    if name.contains("1.5-flash") {
        return Some(ModelCapabilities {
            tools: true,
            vision: true,
            reasoning: false,
            prompt_cache: true,
            max_context_tokens: 1_048_576,
            max_output_tokens: 8_192,
        });
    }
    None
}

/// Open-weight families served by OpenAI compatible gateways (vLLM, Ollama,
/// OpenRouter, DeepSeek). The limits depend on the deployment, so the numbers
/// below are the documented *upstream* limits of the reference checkpoints and
/// are deliberately conservative.
fn open_weight_family(name: &str) -> Option<ModelCapabilities> {
    if name.starts_with("llama") {
        // Llama 3.1 and later reach 128k; the original Llama 3 stops at 8k.
        let long_context = name.contains("3.1")
            || name.contains("3.2")
            || name.contains("3.3")
            || name.starts_with("llama4");
        return Some(ModelCapabilities {
            tools: true,
            vision: name.contains("vision"),
            reasoning: false,
            prompt_cache: false,
            max_context_tokens: if long_context { 128_000 } else { 8_192 },
            // 估算，需按厂商文档复核：推理引擎的默认输出上限各不相同。
            max_output_tokens: 4_096,
        });
    }
    if name.starts_with("qwen") {
        return Some(ModelCapabilities {
            tools: true,
            vision: name.contains("vl") || name.contains("vision"),
            reasoning: name.starts_with("qwen3"),
            prompt_cache: false,
            // 估算，需按厂商文档复核：Qwen2.5 原生 32k，Qwen3 可扩展到 128k。
            max_context_tokens: 32_768,
            // 估算，需按厂商文档复核。
            max_output_tokens: 8_192,
        });
    }
    if name.starts_with("deepseek") {
        if name.contains("reasoner") || name.starts_with("deepseek-r1") {
            return Some(ModelCapabilities {
                // 保守：R1 系列对工具调用的支持随版本变化，先按不支持处理。
                tools: false,
                vision: false,
                reasoning: true,
                prompt_cache: true,
                // 估算，需按厂商文档复核。
                max_context_tokens: 128_000,
                // 估算，需按厂商文档复核。
                max_output_tokens: 64_000,
            });
        }
        return Some(ModelCapabilities {
            tools: true,
            vision: false,
            reasoning: false,
            prompt_cache: true,
            // 估算，需按厂商文档复核。
            max_context_tokens: 128_000,
            max_output_tokens: 8_192,
        });
    }
    if name.starts_with("mistral") || name.starts_with("mixtral") || name.starts_with("codestral") {
        return Some(ModelCapabilities {
            tools: true,
            vision: false,
            reasoning: false,
            prompt_cache: false,
            // 估算，需按厂商文档复核。
            max_context_tokens: 32_768,
            max_output_tokens: 8_192,
        });
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn openai_families_are_recognised() {
        let gpt4o = capabilities_for("openai", "gpt-4o");
        assert!(gpt4o.tools && gpt4o.vision && !gpt4o.reasoning && gpt4o.prompt_cache);
        assert_eq!(gpt4o.max_context_tokens, 128_000);
        assert_eq!(gpt4o.max_output_tokens, 16_384);

        let gpt41 = capabilities_for("openai", "gpt-4.1-mini");
        assert!(gpt41.tools && gpt41.vision && !gpt41.reasoning);
        assert_eq!(gpt41.max_context_tokens, 1_000_000);
        assert_eq!(gpt41.max_output_tokens, 32_768);

        let o3 = capabilities_for("openai", "o3");
        assert!(o3.reasoning && o3.tools && o3.vision);
        assert_eq!(o3.max_context_tokens, 200_000);
        assert_eq!(o3.max_output_tokens, 100_000);
    }

    #[test]
    fn o3_mini_is_text_only() {
        let caps = capabilities_for("openai", "o3-mini");
        assert!(caps.reasoning && caps.tools);
        assert!(!caps.vision);
        assert_eq!(caps.max_context_tokens, 200_000);
    }

    #[test]
    fn anthropic_families_are_recognised() {
        let sonnet = capabilities_for("anthropic", "claude-sonnet-4-5");
        assert!(sonnet.tools && sonnet.vision && sonnet.reasoning && sonnet.prompt_cache);
        assert_eq!(sonnet.max_context_tokens, 200_000);
        assert_eq!(sonnet.max_output_tokens, 64_000);

        let opus = capabilities_for("anthropic", "claude-opus-4-1");
        assert!(opus.reasoning && opus.tools);
        assert_eq!(opus.max_context_tokens, 200_000);
        assert_eq!(opus.max_output_tokens, 32_000);

        let haiku = capabilities_for("anthropic", "claude-3-5-haiku-latest");
        assert!(haiku.tools && !haiku.reasoning);
        assert_eq!(haiku.max_output_tokens, 8_192);

        let opus3 = capabilities_for("anthropic", "claude-3-opus-20240229");
        assert!(!opus3.reasoning);
        assert_eq!(opus3.max_output_tokens, 4_096);
    }

    #[test]
    fn gemini_families_are_recognised() {
        let pro = capabilities_for("gemini", "gemini-2.5-pro");
        assert!(pro.tools && pro.vision && pro.reasoning && pro.prompt_cache);
        assert_eq!(pro.max_context_tokens, 1_048_576);
        assert_eq!(pro.max_output_tokens, 65_536);

        let flash = capabilities_for("gemini", "gemini-2.5-flash");
        assert!(flash.reasoning);
        assert_eq!(flash.max_context_tokens, 1_048_576);

        let flash2 = capabilities_for("gemini", "gemini-2.0-flash");
        assert!(!flash2.reasoning);
        assert_eq!(flash2.max_output_tokens, 8_192);

        let old = capabilities_for("gemini", "gemini-1.5-pro");
        assert_eq!(old.max_context_tokens, 2_097_152);
    }

    #[test]
    fn open_weight_families_are_recognised() {
        let llama = capabilities_for("openai-compat", "llama3.1:8b");
        assert!(llama.tools && !llama.vision && !llama.reasoning && !llama.prompt_cache);
        assert_eq!(llama.max_context_tokens, 128_000);

        let llama3 = capabilities_for("openai-compat", "llama3:8b");
        assert_eq!(llama3.max_context_tokens, 8_192);

        let vision = capabilities_for("openai-compat", "llama3.2-vision:11b");
        assert!(vision.vision);

        let qwen = capabilities_for("openai-compat", "Qwen/Qwen2.5-7B-Instruct");
        assert!(qwen.tools && !qwen.vision && !qwen.reasoning);
        assert_eq!(qwen.max_context_tokens, 32_768);

        let qwen3 = capabilities_for("openai-compat", "qwen3:8b");
        assert!(qwen3.reasoning);

        let qwen_vl = capabilities_for("openai-compat", "qwen2.5-vl:7b");
        assert!(qwen_vl.vision);
    }

    #[test]
    fn deepseek_models_are_recognised() {
        let chat = capabilities_for("openai-compat", "deepseek-chat");
        assert!(chat.tools && !chat.reasoning && chat.prompt_cache);
        assert_eq!(chat.max_context_tokens, 128_000);

        let reasoner = capabilities_for("openai-compat", "deepseek-reasoner");
        assert!(reasoner.reasoning && !reasoner.tools);
        assert_eq!(reasoner.max_output_tokens, 64_000);
    }

    #[test]
    fn unknown_models_and_providers_fall_back_to_conservative() {
        assert_eq!(
            capabilities_for("openai", "some-unknown-model"),
            ModelCapabilities::conservative()
        );
        assert_eq!(
            capabilities_for("anthropic", "gpt-4o"),
            ModelCapabilities::conservative(),
            "a model id only matches inside its own provider table"
        );
        assert_eq!(
            capabilities_for("mystery-vendor", "gpt-4o"),
            ModelCapabilities::conservative()
        );
        assert_eq!(
            capabilities_for("openai-compat", "totally-local-model"),
            ModelCapabilities::conservative()
        );
    }

    #[test]
    fn vendor_prefixes_and_tags_are_stripped() {
        assert_eq!(
            capabilities_for("openai-compat", "anthropic/claude-sonnet-4-5"),
            capabilities_for("anthropic", "claude-sonnet-4-5")
        );
        assert_eq!(
            capabilities_for("openai-compat", "openai/gpt-4o"),
            capabilities_for("openai", "gpt-4o")
        );
        assert_eq!(
            capabilities_for("openai-compat", "google/gemini-2.5-pro"),
            capabilities_for("gemini", "gemini-2.5-pro")
        );
        assert_eq!(
            capabilities_for("openai-compat", "LLAMA3.1:latest"),
            capabilities_for("openai-compat", "llama3.1:8b")
        );
    }

    #[test]
    fn known_models_match_the_matrix_and_have_no_duplicates() {
        let models = known_models();
        assert!(models.len() >= 10);

        let mut seen = std::collections::BTreeSet::new();
        for info in &models {
            assert!(
                seen.insert((info.provider.clone(), info.id.clone())),
                "duplicate model entry {} / {}",
                info.provider,
                info.id
            );
            assert!(!info.display_name.is_empty());
            assert_eq!(
                info.capabilities,
                capabilities_for(&info.provider, &info.id),
                "{} / {} disagrees with capabilities_for",
                info.provider,
                info.id
            );
            assert_ne!(
                info.capabilities,
                ModelCapabilities::conservative(),
                "{} / {} has no known capabilities",
                info.provider,
                info.id
            );
        }

        for provider in ["openai", "anthropic", "gemini", "openai-compat"] {
            assert!(
                models.iter().any(|info| info.provider == provider),
                "no model listed for {provider}"
            );
        }
    }

    #[test]
    fn provider_for_model_keeps_ollama_tags_and_accepts_explicit_prefixes() {
        assert_eq!(provider_for_model("gpt-4o"), Some("openai"));
        assert_eq!(provider_for_model("claude-sonnet-4-5"), Some("anthropic"));
        assert_eq!(provider_for_model("gemini-2.5-pro"), Some("gemini"));
        assert_eq!(provider_for_model("llama3.1:8b"), Some("openai-compat"));
        assert_eq!(provider_for_model("anthropic:gpt-4o"), Some("anthropic"));
        assert_eq!(provider_for_model("unknown-model"), None);
        assert_eq!(upstream_model_id("anthropic:gpt-4o"), "gpt-4o");
        assert_eq!(upstream_model_id("llama3.1:8b"), "llama3.1:8b");
    }

    #[test]
    fn extra_models_parse_and_can_override_capabilities() {
        let models = parse_extra_models(
            r#"[
                {
                    "provider": "openai-compat",
                    "id": "claude-deepseek-v4.1-flash",
                    "display_name": "DeepSeek V4.1 Flash",
                    "capabilities": {
                        "reasoning": true,
                        "max_context_tokens": 1000000,
                        "max_output_tokens": 65536
                    }
                },
                { "provider": "unknown-vendor", "id": "ignored" }
            ]"#,
        );
        assert_eq!(models.len(), 1);
        let model = &models[0];
        assert_eq!(model.provider, "openai-compat");
        assert_eq!(model.id, "claude-deepseek-v4.1-flash");
        assert_eq!(model.display_name, "DeepSeek V4.1 Flash");
        assert!(model.capabilities.reasoning);
        assert_eq!(model.capabilities.max_context_tokens, 1_000_000);
        assert_eq!(model.capabilities.max_output_tokens, 65_536);
    }

    #[test]
    fn model_info_roundtrips_through_serde() {
        let info = known_models().remove(0);
        let encoded = serde_json::to_string(&info).unwrap();
        let decoded: ModelInfo = serde_json::from_str(&encoded).unwrap();
        assert_eq!(decoded, info);
        let value: serde_json::Value = serde_json::from_str(&encoded).unwrap();
        assert!(value["id"].is_string());
        assert!(value["provider"].is_string());
        assert!(value["capabilities"]["max_context_tokens"].is_number());
    }

    #[test]
    fn model_config_selector_roundtrips_and_strips_upstream_id() {
        let selector = model_config_selector("00000000-0000-0000-0000-000000000001", "llama3.1:8b");
        assert_eq!(
            parse_model_config_selector(&selector),
            Some(("00000000-0000-0000-0000-000000000001", "llama3.1:8b"))
        );
        assert_eq!(upstream_model_id(&selector), "llama3.1:8b");
    }
}
