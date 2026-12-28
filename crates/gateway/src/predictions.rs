//! Composer predictions for the next user message.
//!
//! Predictions are generated from the visible tail of a conversation and never
//! include reasoning or tool payloads. The endpoint is advisory: failures are
//! reported to the client, which keeps the composer usable without a hint.

use std::sync::Arc;

use futures_util::StreamExt;
use lanting_provider::{ChatMessage, ChatRequest, ModelProvider, StreamEvent, upstream_model_id};
use lanting_store::StoreError;
use lanting_types::{Message, Part, Role};
use serde::{Deserialize, Serialize};

use crate::agent_builder::AgentDraftError;

const MAX_MESSAGE_CHARS: usize = 1_500;
const MAX_TRANSCRIPT_CHARS: usize = 12_000;
const MAX_TRANSCRIPT_MESSAGES: usize = 12;
const MAX_SUGGESTION_CHARS: usize = 300;
const MAX_PREDICTION_OUTPUT_TOKENS: u32 = 240;

const PREDICTION_SYSTEM_PROMPT: &str = r#"You predict the user's likely next message in a chat.
Given the recent conversation, write one concise, natural message the user might send next.
Rules:
- Use the same language as the latest user message.
- Keep it between 2 and 18 words.
- Make it a plausible continuation, follow-up question, or answer to the assistant.
- Do not answer on behalf of the assistant.
- Return ONLY a JSON object with one key: {"suggestion":"..."}
- Do not wrap the JSON in Markdown fences."#;

/// The next-message suggestion returned to the client.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PredictionView {
    /// Suggested next user message, or `null` when the latest turn is not
    /// eligible for a prediction.
    pub suggestion: Option<String>,
    /// Model selector used for the prediction.
    pub model: String,
}

/// Why a composer prediction could not be generated.
#[derive(Debug, thiserror::Error)]
pub enum PredictionError {
    /// Request input is invalid.
    #[error("invalid prediction request: {0}")]
    InvalidInput(String),
    /// No provider credential or endpoint is configured.
    #[error("composer prediction is not configured: {0}")]
    NotConfigured(String),
    /// A BYOK credential could not be decrypted.
    #[error("composer prediction credential error: {0}")]
    Credential(String),
    /// The provider call failed.
    #[error("composer prediction provider error: {0}")]
    Provider(String),
    /// The provider returned text that is not a usable suggestion.
    #[error("composer prediction returned invalid output: {0}")]
    InvalidOutput(String),
    /// Persistence failed.
    #[error(transparent)]
    Store(#[from] StoreError),
}

impl From<AgentDraftError> for PredictionError {
    fn from(err: AgentDraftError) -> Self {
        match err {
            AgentDraftError::InvalidInput(message) => Self::InvalidInput(message),
            AgentDraftError::NotConfigured(message) => Self::NotConfigured(message),
            AgentDraftError::Credential(message) => Self::Credential(message),
            AgentDraftError::Provider(message) => Self::Provider(message),
            AgentDraftError::InvalidOutput(message) => Self::InvalidOutput(message),
            AgentDraftError::Store(store_err) => Self::Store(store_err),
        }
    }
}

/// Builds a bounded transcript from the visible message parts only.
pub fn prediction_transcript(messages: &[Message]) -> String {
    let mut lines = Vec::new();
    let mut total_chars = 0;
    for message in messages.iter().rev() {
        let role = match message.role {
            Role::User => "User",
            Role::Assistant => "Assistant",
            Role::System | Role::Tool => continue,
        };
        let text = message_text(message);
        if text.is_empty() {
            continue;
        }
        let line = format!("{role}: {text}");
        let line_chars = line.chars().count() + 2;
        if !lines.is_empty() && total_chars + line_chars > MAX_TRANSCRIPT_CHARS {
            break;
        }
        total_chars += line_chars;
        lines.push(line);
        if lines.len() >= MAX_TRANSCRIPT_MESSAGES {
            break;
        }
    }
    lines.reverse();
    lines.join("\n\n")
}

/// Asks a provider for one short next-message suggestion.
pub async fn predict_with_provider(
    provider: Arc<dyn ModelProvider>,
    selector: &str,
    transcript: &str,
) -> Result<String, PredictionError> {
    if transcript.trim().is_empty() {
        return Err(PredictionError::InvalidOutput(
            "conversation has no visible text".to_owned(),
        ));
    }
    let mut stream = provider
        .stream_chat(ChatRequest {
            model: upstream_model_id(selector).to_owned(),
            system: Some(PREDICTION_SYSTEM_PROMPT.to_owned()),
            messages: vec![ChatMessage::new(
                Role::User,
                vec![Part::Text {
                    text: transcript.to_owned(),
                }],
            )],
            tools: Vec::new(),
            max_output_tokens: Some(MAX_PREDICTION_OUTPUT_TOKENS),
            temperature: Some(0.4),
            reasoning_effort: None,
        })
        .await
        .map_err(|err| PredictionError::Provider(err.to_string()))?;
    let mut text = String::new();
    while let Some(event) = stream.next().await {
        match event.map_err(|err| PredictionError::Provider(err.to_string()))? {
            StreamEvent::TextDelta { text: delta } => text.push_str(&delta),
            StreamEvent::Finished { .. } => break,
            _ => {}
        }
    }
    parse_prediction_output(&text)
}

/// Parses a model response into one bounded suggestion.
pub fn parse_prediction_output(raw: &str) -> Result<String, PredictionError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(PredictionError::InvalidOutput(
            "empty model response".to_owned(),
        ));
    }
    let without_fence = strip_code_fence(trimmed);
    let from_json = extract_json_object(without_fence)
        .and_then(|body| serde_json::from_str::<serde_json::Value>(body).ok())
        .and_then(|value| {
            value
                .get("suggestion")
                .and_then(|item| item.as_str())
                .map(str::to_owned)
        });
    let suggestion = match from_json {
        Some(value) => value,
        None => without_fence
            .lines()
            .map(str::trim)
            .find(|line| !line.is_empty())
            .unwrap_or("")
            .trim_start_matches(['-', '*', ' '])
            .trim_matches(['"', '\''])
            .to_owned(),
    };
    let suggestion = suggestion.trim();
    if suggestion.is_empty() {
        return Err(PredictionError::InvalidOutput(
            "suggestion is empty".to_owned(),
        ));
    }
    if suggestion.chars().count() > MAX_SUGGESTION_CHARS {
        return Err(PredictionError::InvalidOutput(format!(
            "suggestion must be at most {MAX_SUGGESTION_CHARS} characters"
        )));
    }
    Ok(suggestion.to_owned())
}

/// Deterministic suggestion used by the offline development model.
pub fn mock_prediction(messages: &[Message]) -> Option<String> {
    let assistant = messages
        .iter()
        .rev()
        .find(|message| message.role == Role::Assistant)
        .map(message_text)
        .unwrap_or_default();
    let user = messages
        .iter()
        .rev()
        .find(|message| message.role == Role::User)
        .map(message_text)
        .unwrap_or_default();
    if assistant.trim_end().ends_with('?') || assistant.trim_end().ends_with('？') {
        return Some("I can answer that".to_owned());
    }
    if user.to_ascii_lowercase().contains("summar") {
        return Some("Turn that into an action list".to_owned());
    }
    Some("Give me a concrete example".to_owned())
}

fn message_text(message: &Message) -> String {
    let mut parts = Vec::new();
    for part in &message.parts {
        match part {
            Part::Text { text } => parts.push(text.clone()),
            Part::Attachment { name, text, .. } => parts.push(format!("[{name}]\n{text}")),
            Part::Image { .. } => parts.push("[image]".to_owned()),
            Part::Video { .. } => parts.push("[video]".to_owned()),
            Part::File { name, .. } => parts.push(format!("[file: {name}]")),
            Part::Reasoning { .. } | Part::ToolCall { .. } | Part::ToolResult { .. } => {}
        }
    }
    truncate_chars(parts.join("\n").trim(), MAX_MESSAGE_CHARS)
}

fn truncate_chars(value: &str, max_chars: usize) -> String {
    if value.chars().count() <= max_chars {
        return value.to_owned();
    }
    value.chars().take(max_chars).collect()
}

fn strip_code_fence(value: &str) -> &str {
    if let Some(rest) = value.strip_prefix("```") {
        let body = rest.split_once('\n').map(|(_, body)| body).unwrap_or(rest);
        return body.strip_suffix("```").unwrap_or(body).trim();
    }
    value
}

fn extract_json_object(value: &str) -> Option<&str> {
    let start = value.find('{')?;
    let end = value.rfind('}')?;
    (end >= start).then_some(&value[start..=end])
}

#[cfg(test)]
mod tests {
    use super::*;
    use lanting_provider::{MockProvider, ScriptedTurn};
    use lanting_types::{MessageId, SessionId};
    use uuid::Uuid;

    fn message(role: Role, parts: Vec<Part>) -> Message {
        Message {
            id: MessageId::new(Uuid::new_v4()),
            session_id: SessionId::new(Uuid::new_v4()),
            role,
            parts,
            run_id: None,
            created_at: chrono::Utc::now(),
        }
    }

    #[test]
    fn transcript_skips_reasoning_and_tool_payloads() {
        let messages = vec![
            message(
                Role::User,
                vec![Part::Text {
                    text: "hello".to_owned(),
                }],
            ),
            message(
                Role::Assistant,
                vec![
                    Part::Reasoning {
                        text: "private reasoning".to_owned(),
                    },
                    Part::ToolCall {
                        id: "call-1".to_owned(),
                        name: "shell".to_owned(),
                        args: serde_json::json!({"cmd": "secret"}),
                    },
                    Part::ToolResult {
                        id: "call-1".to_owned(),
                        content: "secret output".to_owned(),
                        is_error: false,
                    },
                    Part::Text {
                        text: "visible answer".to_owned(),
                    },
                ],
            ),
        ];
        let transcript = prediction_transcript(&messages);
        assert!(transcript.contains("User: hello"));
        assert!(transcript.contains("Assistant: visible answer"));
        assert!(!transcript.contains("private reasoning"));
        assert!(!transcript.contains("secret"));
    }

    #[test]
    fn prediction_output_accepts_json_fences_and_plain_text() {
        assert_eq!(
            parse_prediction_output(r#"{"suggestion":"Show me the code"}"#).unwrap(),
            "Show me the code"
        );
        assert_eq!(
            parse_prediction_output("```json\n{\"suggestion\":\"Compare both options\"}\n```")
                .unwrap(),
            "Compare both options"
        );
        assert_eq!(
            parse_prediction_output("- Give me a short summary").unwrap(),
            "Give me a short summary"
        );
        assert!(parse_prediction_output("").is_err());
        assert!(parse_prediction_output(&"x".repeat(MAX_SUGGESTION_CHARS + 1)).is_err());
    }

    #[tokio::test]
    async fn provider_prediction_is_parsed() {
        let provider = Arc::new(MockProvider::new(vec![ScriptedTurn::text(
            r#"{"suggestion":"Show me a concrete example"}"#,
        )]));
        let suggestion = predict_with_provider(provider, "openai:gpt-5-mini", "User: help")
            .await
            .expect("prediction");
        assert_eq!(suggestion, "Show me a concrete example");
    }

    #[test]
    fn mock_prediction_uses_latest_turn_shape() {
        let question = vec![
            message(
                Role::User,
                vec![Part::Text {
                    text: "help".to_owned(),
                }],
            ),
            message(
                Role::Assistant,
                vec![Part::Text {
                    text: "Which format do you want?".to_owned(),
                }],
            ),
        ];
        assert_eq!(
            mock_prediction(&question).as_deref(),
            Some("I can answer that")
        );
    }
}
