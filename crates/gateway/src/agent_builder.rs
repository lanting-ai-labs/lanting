//! Natural-language Agent Builder drafts.
//!
//! The endpoint asks the caller's selected provider for a structured draft and
//! validates every field before returning it to the client. The client keeps
//! the draft editable; this module never persists an Agent.

use std::sync::Arc;

use futures_util::StreamExt;
use lanting_provider::{ChatMessage, ChatRequest, ModelProvider, StreamEvent, upstream_model_id};
use lanting_types::{Part, Role};
use serde::{Deserialize, Serialize};

/// Maximum characters accepted for a builder description.
pub const MAX_AGENT_DESCRIPTION_CHARS: usize = 4_000;
/// Maximum characters accepted for a model selector.
pub const MAX_AGENT_MODEL_CHARS: usize = 200;
const MAX_AGENT_NAME_CHARS: usize = 80;
const MAX_AGENT_PUBLIC_DESCRIPTION_CHARS: usize = 2_000;
const MAX_AGENT_PROMPT_CHARS: usize = 20_000;
const MAX_AGENT_STARTERS: usize = 6;
const MAX_AGENT_STARTER_CHARS: usize = 300;
const MAX_AGENT_DRAFT_OUTPUT_TOKENS: u32 = 6_000;

const AGENT_DRAFT_SYSTEM_PROMPT: &str = r#"You design reusable AI assistants.
Return ONLY one valid JSON object with these keys:
- "name": concise assistant name, at most 80 characters
- "description": public one-paragraph description, at most 2000 characters
- "system_prompt": complete, standalone operating instructions, at most 20000 characters
- "conversation_starters": array of 0 to 6 short suggested first prompts

Make the instructions concrete, scoped, testable and safe. Do not mention the builder, this JSON schema, or hidden implementation details. Do not wrap the JSON in Markdown fences."#;

/// Editable Agent configuration generated from a natural-language description.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentDraftView {
    /// Suggested Agent name.
    pub name: String,
    /// Suggested public description.
    pub description: String,
    /// Suggested system prompt.
    pub system_prompt: String,
    /// Suggested conversation starters.
    pub conversation_starters: Vec<String>,
    /// Model selector used to generate the draft.
    pub model: String,
}

/// Why an Agent Builder draft could not be generated.
#[derive(Debug, thiserror::Error)]
pub enum AgentDraftError {
    /// Request input is invalid.
    #[error("invalid Agent Builder request: {0}")]
    InvalidInput(String),
    /// No provider credential or endpoint is configured.
    #[error("Agent Builder is not configured: {0}")]
    NotConfigured(String),
    /// A BYOK credential could not be decrypted.
    #[error("Agent Builder credential error: {0}")]
    Credential(String),
    /// The provider call failed.
    #[error("Agent Builder provider error: {0}")]
    Provider(String),
    /// The provider returned text that is not a valid draft.
    #[error("Agent Builder returned an invalid draft: {0}")]
    InvalidOutput(String),
    /// Persistence failed.
    #[error(transparent)]
    Store(#[from] lanting_store::StoreError),
}

/// Validates and trims a builder description.
pub fn normalize_agent_description(raw: &str) -> Result<String, AgentDraftError> {
    let description = raw.trim();
    if description.is_empty() {
        return Err(AgentDraftError::InvalidInput(
            "description must not be empty".to_owned(),
        ));
    }
    if description.chars().count() > MAX_AGENT_DESCRIPTION_CHARS {
        return Err(AgentDraftError::InvalidInput(format!(
            "description must be at most {MAX_AGENT_DESCRIPTION_CHARS} characters"
        )));
    }
    Ok(description.to_owned())
}

/// Validates and trims an optional model selector.
pub fn normalize_agent_draft_model(
    raw: Option<&str>,
    default_model: &str,
) -> Result<String, AgentDraftError> {
    let model = raw
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or(default_model)
        .trim();
    if model.is_empty() {
        return Err(AgentDraftError::InvalidInput(
            "model must not be empty".to_owned(),
        ));
    }
    if model.chars().count() > MAX_AGENT_MODEL_CHARS {
        return Err(AgentDraftError::InvalidInput(format!(
            "model must be at most {MAX_AGENT_MODEL_CHARS} characters"
        )));
    }
    Ok(model.to_owned())
}

/// Uses a provider to turn a user description into an editable Agent draft.
pub async fn draft_agent_with_provider(
    provider: Arc<dyn ModelProvider>,
    selector: &str,
    description: &str,
) -> Result<AgentDraftView, AgentDraftError> {
    let mut stream = provider
        .stream_chat(ChatRequest {
            model: upstream_model_id(selector).to_owned(),
            system: Some(AGENT_DRAFT_SYSTEM_PROMPT.to_owned()),
            messages: vec![ChatMessage::new(
                Role::User,
                vec![Part::Text {
                    text: description.to_owned(),
                }],
            )],
            tools: Vec::new(),
            max_output_tokens: Some(MAX_AGENT_DRAFT_OUTPUT_TOKENS),
            temperature: Some(0.2),
            reasoning_effort: None,
        })
        .await
        .map_err(|err| AgentDraftError::Provider(err.to_string()))?;
    let mut text = String::new();
    while let Some(event) = stream.next().await {
        match event.map_err(|err| AgentDraftError::Provider(err.to_string()))? {
            StreamEvent::TextDelta { text: delta } => text.push_str(&delta),
            StreamEvent::Finished { .. } => break,
            _ => {}
        }
    }
    parse_agent_draft_output(&text, selector)
}

/// Parses and validates the model's JSON response.
pub fn parse_agent_draft_output(
    raw: &str,
    selector: &str,
) -> Result<AgentDraftView, AgentDraftError> {
    let trimmed = raw.trim();
    let without_fence = if let Some(rest) = trimmed.strip_prefix("```") {
        let body = rest.split_once('\n').map(|(_, body)| body).unwrap_or(rest);
        body.strip_suffix("```").unwrap_or(body).trim()
    } else {
        trimmed
    };
    let start = without_fence
        .find('{')
        .ok_or_else(|| AgentDraftError::InvalidOutput("missing JSON object".to_owned()))?;
    let end = without_fence
        .rfind('}')
        .filter(|end| *end >= start)
        .ok_or_else(|| AgentDraftError::InvalidOutput("missing JSON object".to_owned()))?;
    let raw_draft: RawAgentDraft = serde_json::from_str(&without_fence[start..=end])
        .map_err(|err| AgentDraftError::InvalidOutput(format!("invalid JSON: {err}")))?;
    let name = validate_draft_text("name", raw_draft.name, MAX_AGENT_NAME_CHARS)?;
    let description = validate_draft_text(
        "description",
        raw_draft.description,
        MAX_AGENT_PUBLIC_DESCRIPTION_CHARS,
    )?;
    let system_prompt = validate_draft_text(
        "system_prompt",
        raw_draft.system_prompt,
        MAX_AGENT_PROMPT_CHARS,
    )?;
    if raw_draft.conversation_starters.len() > MAX_AGENT_STARTERS {
        return Err(AgentDraftError::InvalidOutput(format!(
            "conversation_starters must contain at most {MAX_AGENT_STARTERS} items"
        )));
    }
    let mut conversation_starters = Vec::new();
    for starter in raw_draft.conversation_starters {
        let starter = starter.trim();
        if starter.is_empty() {
            continue;
        }
        if starter.chars().count() > MAX_AGENT_STARTER_CHARS {
            return Err(AgentDraftError::InvalidOutput(format!(
                "each conversation starter must be at most {MAX_AGENT_STARTER_CHARS} characters"
            )));
        }
        if !conversation_starters
            .iter()
            .any(|existing: &String| existing == starter)
        {
            conversation_starters.push(starter.to_owned());
        }
    }
    Ok(AgentDraftView {
        name,
        description,
        system_prompt,
        conversation_starters,
        model: selector.to_owned(),
    })
}

/// Produces an offline deterministic draft for the development `mock-model`.
pub fn mock_agent_draft(description: &str, selector: &str) -> AgentDraftView {
    AgentDraftView {
        name: "Custom Assistant".to_owned(),
        description: description.to_owned(),
        system_prompt: format!(
            "You are a focused assistant for this use case:\n\n{description}\n\nBe accurate, ask for missing critical details, and keep responses actionable."
        ),
        conversation_starters: vec![
            "Help me get started".to_owned(),
            "What can you help me with?".to_owned(),
        ],
        model: selector.to_owned(),
    }
}

#[derive(Debug, Deserialize)]
struct RawAgentDraft {
    #[serde(default)]
    name: String,
    #[serde(default)]
    description: String,
    #[serde(default)]
    system_prompt: String,
    #[serde(default)]
    conversation_starters: Vec<String>,
}

fn validate_draft_text(
    field: &str,
    raw: String,
    max_chars: usize,
) -> Result<String, AgentDraftError> {
    let value = raw.trim();
    if value.is_empty() {
        return Err(AgentDraftError::InvalidOutput(format!(
            "{field} must not be empty"
        )));
    }
    if value.chars().count() > max_chars {
        return Err(AgentDraftError::InvalidOutput(format!(
            "{field} must be at most {max_chars} characters"
        )));
    }
    Ok(value.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use lanting_provider::{MockProvider, ScriptedTurn};
    use serde_json::json;

    #[tokio::test]
    async fn provider_draft_is_parsed_and_validated() {
        let response = json!({
            "name": "Paper Scout",
            "description": "Finds and summarizes relevant papers.",
            "system_prompt": "Search reliable sources and cite every claim.",
            "conversation_starters": ["Find recent papers", "Summarize this paper"]
        })
        .to_string();
        let provider = Arc::new(MockProvider::new(vec![ScriptedTurn::text(format!(
            "```json\n{response}\n```"
        ))]));
        let draft = draft_agent_with_provider(
            provider,
            "openai:gpt-5-mini",
            "Help researchers track papers",
        )
        .await
        .expect("draft");
        assert_eq!(draft.name, "Paper Scout");
        assert_eq!(draft.model, "openai:gpt-5-mini");
        assert_eq!(draft.conversation_starters.len(), 2);
    }

    #[test]
    fn draft_validation_rejects_missing_fields_and_excess_starters() {
        let error = parse_agent_draft_output(
            &json!({
                "name": "Bad",
                "description": "Missing prompt",
                "conversation_starters": []
            })
            .to_string(),
            "mock-model",
        )
        .unwrap_err();
        assert!(matches!(error, AgentDraftError::InvalidOutput(_)));

        let starters: Vec<String> = (0..7).map(|index| format!("starter {index}")).collect();
        let error = parse_agent_draft_output(
            &json!({
                "name": "Too many",
                "description": "Description",
                "system_prompt": "Prompt",
                "conversation_starters": starters
            })
            .to_string(),
            "mock-model",
        )
        .unwrap_err();
        assert!(matches!(error, AgentDraftError::InvalidOutput(_)));
    }
}
