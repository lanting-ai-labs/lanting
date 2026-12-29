//! Pure context-window planning.
//!
//! The planner estimates the prompt cost of the system prompt, tool
//! definitions, and conversation history, then retains the newest complete
//! suffix that fits after reserving the model's output allowance. It performs
//! no I/O and does not mutate its inputs.

use std::fmt;

use lanting_provider::{ChatMessage, ModelCapabilities, ToolSpec};
use lanting_types::{Part, Role};

const ASCII_CHARS_PER_TOKEN: u32 = 4;
const NON_ASCII_TOKENS_PER_CHAR: u32 = 2;

const SYSTEM_OVERHEAD_TOKENS: u32 = 4;
const MESSAGE_OVERHEAD_TOKENS: u32 = 4;
const PART_OVERHEAD_TOKENS: u32 = 2;
const TOOL_DEFINITION_OVERHEAD_TOKENS: u32 = 8;
const TOOL_CALL_OVERHEAD_TOKENS: u32 = 4;
const TOOL_RESULT_OVERHEAD_TOKENS: u32 = 4;
const ATTACHMENT_OVERHEAD_TOKENS: u32 = 4;

const IMAGE_REFERENCE_TOKENS: u32 = 256;
const VIDEO_REFERENCE_TOKENS: u32 = 512;
const FILE_REFERENCE_TOKENS: u32 = 64;

/// The result of planning a model request against its input-token budget.
#[derive(Clone, Debug, PartialEq)]
pub struct ContextPlan {
    /// The retained, oldest-first suffix of conversation messages.
    pub messages: Vec<ChatMessage>,
    /// Estimated tokens for the system prompt, tools, and retained messages.
    pub estimated_input_tokens: u32,
    /// Input tokens available after reserving the model's output allowance.
    pub available_input_tokens: u32,
    /// Number of messages omitted from the beginning of the history.
    pub dropped_messages: usize,
}

/// A request that cannot be planned within the model's input-token budget.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ContextPlanError {
    /// The system prompt and tool definitions alone exceed the input budget.
    FixedInputExceedsBudget {
        /// Estimated tokens required by the system prompt and tools.
        estimated_input_tokens: u32,
        /// Input tokens available after reserving output tokens.
        available_input_tokens: u32,
    },
    /// The newest atomic message group cannot fit in the remaining budget.
    LatestGroupExceedsBudget {
        /// Estimated tokens required by the newest atomic group.
        group_tokens: u32,
        /// Estimated tokens required by the system prompt and tools.
        fixed_input_tokens: u32,
        /// Input tokens available after reserving output tokens.
        available_input_tokens: u32,
    },
}

impl fmt::Display for ContextPlanError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::FixedInputExceedsBudget {
                estimated_input_tokens,
                available_input_tokens,
            } => write!(
                formatter,
                "system prompt and tools require {estimated_input_tokens} input tokens, \
                 but only {available_input_tokens} are available after reserving output tokens"
            ),
            Self::LatestGroupExceedsBudget {
                group_tokens,
                fixed_input_tokens,
                available_input_tokens,
            } => write!(
                formatter,
                "the latest complete message group requires {group_tokens} tokens on top of \
                 {fixed_input_tokens} fixed input tokens, but only {available_input_tokens} \
                 input tokens are available after reserving output tokens"
            ),
        }
    }
}

impl std::error::Error for ContextPlanError {}

/// Plans the conversation suffix that fits in a model's context window.
///
/// Output tokens are reserved from `capabilities.max_context_tokens`. The
/// system prompt and tools are always accounted for first, and messages are
/// then retained from newest to oldest. A message containing a tool call and
/// all immediately following `Role::Tool` messages form one indivisible group.
pub fn plan_context(
    capabilities: &ModelCapabilities,
    system: Option<&str>,
    messages: &[ChatMessage],
    tools: &[ToolSpec],
) -> Result<ContextPlan, ContextPlanError> {
    let available_input_tokens = capabilities
        .max_context_tokens
        .saturating_sub(capabilities.max_output_tokens);
    let fixed_input_tokens =
        estimate_system_tokens(system).saturating_add(estimate_tools_tokens(tools));

    if fixed_input_tokens > available_input_tokens {
        return Err(ContextPlanError::FixedInputExceedsBudget {
            estimated_input_tokens: fixed_input_tokens,
            available_input_tokens,
        });
    }

    if messages.is_empty() {
        return Ok(ContextPlan {
            messages: Vec::new(),
            estimated_input_tokens: fixed_input_tokens,
            available_input_tokens,
            dropped_messages: 0,
        });
    }

    let message_tokens: Vec<u32> = messages.iter().map(estimate_message_tokens).collect();
    let groups = build_message_groups(messages, &message_tokens);

    let mut estimated_input_tokens = fixed_input_tokens;
    let mut first_kept_message = messages.len();

    for group in groups.iter().rev() {
        let next_total = estimated_input_tokens
            .checked_add(group.tokens)
            .filter(|total| *total <= available_input_tokens);

        let Some(next_total) = next_total else {
            if first_kept_message == messages.len() {
                return Err(ContextPlanError::LatestGroupExceedsBudget {
                    group_tokens: group.tokens,
                    fixed_input_tokens,
                    available_input_tokens,
                });
            }
            break;
        };

        estimated_input_tokens = next_total;
        first_kept_message = group.start;
    }

    Ok(ContextPlan {
        messages: messages[first_kept_message..].to_vec(),
        estimated_input_tokens,
        available_input_tokens,
        dropped_messages: first_kept_message,
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct MessageGroup {
    start: usize,
    tokens: u32,
}

fn build_message_groups(messages: &[ChatMessage], message_tokens: &[u32]) -> Vec<MessageGroup> {
    let mut groups = Vec::new();
    let mut start = 0;

    while start < messages.len() {
        let mut end = start + 1;
        if contains_tool_call(&messages[start]) {
            while end < messages.len() && messages[end].role == Role::Tool {
                end += 1;
            }
        }

        let tokens = message_tokens[start..end]
            .iter()
            .copied()
            .fold(0u32, u32::saturating_add);
        groups.push(MessageGroup { start, tokens });
        start = end;
    }

    groups
}

fn contains_tool_call(message: &ChatMessage) -> bool {
    message
        .parts
        .iter()
        .any(|part| matches!(part, Part::ToolCall { .. }))
}

fn estimate_system_tokens(system: Option<&str>) -> u32 {
    system.map_or(0, |text| {
        SYSTEM_OVERHEAD_TOKENS.saturating_add(estimate_text_tokens(text))
    })
}

fn estimate_tools_tokens(tools: &[ToolSpec]) -> u32 {
    tools.iter().fold(0u32, |total, tool| {
        let tool_tokens = TOOL_DEFINITION_OVERHEAD_TOKENS
            .saturating_add(estimate_text_tokens(&tool.name))
            .saturating_add(estimate_text_tokens(&tool.description))
            .saturating_add(estimate_json_tokens(&tool.schema));
        total.saturating_add(tool_tokens)
    })
}

fn estimate_message_tokens(message: &ChatMessage) -> u32 {
    message
        .parts
        .iter()
        .fold(MESSAGE_OVERHEAD_TOKENS, |total, part| {
            total.saturating_add(estimate_part_tokens(part))
        })
}

fn estimate_part_tokens(part: &Part) -> u32 {
    match part {
        Part::Text { text } | Part::Reasoning { text } => {
            PART_OVERHEAD_TOKENS.saturating_add(estimate_text_tokens(text))
        }
        Part::ToolCall { id, name, args } => PART_OVERHEAD_TOKENS
            .saturating_add(TOOL_CALL_OVERHEAD_TOKENS)
            .saturating_add(estimate_text_tokens(id))
            .saturating_add(estimate_text_tokens(name))
            .saturating_add(estimate_json_tokens(args)),
        Part::ToolResult {
            id,
            content,
            is_error,
        } => PART_OVERHEAD_TOKENS
            .saturating_add(TOOL_RESULT_OVERHEAD_TOKENS)
            .saturating_add(estimate_text_tokens(id))
            .saturating_add(estimate_text_tokens(content))
            .saturating_add(u32::from(*is_error)),
        Part::Image { .. } => PART_OVERHEAD_TOKENS.saturating_add(IMAGE_REFERENCE_TOKENS),
        Part::Video { .. } => PART_OVERHEAD_TOKENS.saturating_add(VIDEO_REFERENCE_TOKENS),
        Part::File { name, mime, .. } => PART_OVERHEAD_TOKENS
            .saturating_add(FILE_REFERENCE_TOKENS)
            .saturating_add(estimate_text_tokens(name))
            .saturating_add(estimate_text_tokens(mime)),
        Part::Attachment { name, mime, text } => PART_OVERHEAD_TOKENS
            .saturating_add(ATTACHMENT_OVERHEAD_TOKENS)
            .saturating_add(estimate_text_tokens(name))
            .saturating_add(estimate_text_tokens(mime))
            .saturating_add(estimate_text_tokens(text)),
    }
}

fn estimate_json_tokens(value: &serde_json::Value) -> u32 {
    serde_json::to_string(value)
        .map(|serialized| estimate_text_tokens(&serialized))
        .unwrap_or(u32::MAX)
}

fn estimate_text_tokens(text: &str) -> u32 {
    let mut tokens = 0u32;
    let mut ascii_run = 0u32;

    for character in text.chars() {
        if character.is_ascii() {
            ascii_run = ascii_run.saturating_add(1);
        } else {
            tokens = tokens
                .saturating_add(ascii_run.div_ceil(ASCII_CHARS_PER_TOKEN))
                .saturating_add(NON_ASCII_TOKENS_PER_CHAR);
            ascii_run = 0;
        }
    }

    tokens.saturating_add(ascii_run.div_ceil(ASCII_CHARS_PER_TOKEN))
}

#[cfg(test)]
mod tests {
    use lanting_provider::ModelCapabilities;
    use lanting_types::Role;
    use serde_json::json;

    use super::*;

    fn capabilities(max_context_tokens: u32, max_output_tokens: u32) -> ModelCapabilities {
        ModelCapabilities {
            tools: true,
            vision: true,
            reasoning: false,
            prompt_cache: false,
            max_context_tokens,
            max_output_tokens,
        }
    }

    fn text_message(role: Role, text: &str) -> ChatMessage {
        ChatMessage::new(
            role,
            vec![Part::Text {
                text: text.to_owned(),
            }],
        )
    }

    fn tool_call_message(id: &str) -> ChatMessage {
        ChatMessage::new(
            Role::Assistant,
            vec![Part::ToolCall {
                id: id.to_owned(),
                name: "lookup".to_owned(),
                args: json!({ "query": "context" }),
            }],
        )
    }

    fn tool_result_message(id: &str, content: &str) -> ChatMessage {
        ChatMessage::new(
            Role::Tool,
            vec![Part::ToolResult {
                id: id.to_owned(),
                content: content.to_owned(),
                is_error: false,
            }],
        )
    }

    #[test]
    fn non_ascii_text_uses_a_conservative_estimate() {
        assert_eq!(estimate_text_tokens("abcd"), 1);
        assert_eq!(estimate_text_tokens("abcde"), 2);
        assert_eq!(estimate_text_tokens("中文"), 4);
        assert!(estimate_text_tokens("中文内容") > estimate_text_tokens("abcdefgh"));
    }

    #[test]
    fn chinese_text_affects_the_plan_budget() {
        let message = text_message(Role::User, "中文内容");
        let message_tokens = estimate_message_tokens(&message);
        let caps = capabilities(message_tokens - 1, 0);

        let error = plan_context(&caps, None, &[message], &[]).unwrap_err();
        assert!(matches!(
            error,
            ContextPlanError::LatestGroupExceedsBudget { .. }
        ));
    }

    #[test]
    fn reserves_output_tokens_and_counts_system_tools_and_messages() {
        let caps = capabilities(1_000, 200);
        let system = "You are a precise assistant.";
        let tools = vec![ToolSpec {
            name: "lookup".to_owned(),
            description: "Look up a record.".to_owned(),
            schema: json!({
                "type": "object",
                "properties": { "query": { "type": "string" } },
                "required": ["query"]
            }),
        }];
        let messages = vec![text_message(Role::User, "hello")];

        let plan = plan_context(&caps, Some(system), &messages, &tools).unwrap();
        let expected = estimate_system_tokens(Some(system))
            + estimate_tools_tokens(&tools)
            + estimate_message_tokens(&messages[0]);

        assert_eq!(plan.available_input_tokens, 800);
        assert_eq!(plan.estimated_input_tokens, expected);
        assert_eq!(plan.dropped_messages, 0);
        assert_eq!(plan.messages, messages);
    }

    #[test]
    fn drops_old_messages_and_keeps_the_newest_complete_suffix() {
        let oldest = text_message(Role::User, "an old message that should be discarded");
        let older = text_message(Role::Assistant, "another old reply");
        let kept_user = text_message(Role::User, "keep this question");
        let kept_reply = text_message(Role::Assistant, "keep this answer");
        let messages = vec![
            oldest.clone(),
            older.clone(),
            kept_user.clone(),
            kept_reply.clone(),
        ];
        let suffix_tokens =
            estimate_message_tokens(&kept_user) + estimate_message_tokens(&kept_reply);
        let caps = capabilities(suffix_tokens, 0);

        let plan = plan_context(&caps, None, &messages, &[]).unwrap();

        assert_eq!(plan.messages, vec![kept_user, kept_reply]);
        assert_eq!(plan.dropped_messages, 2);
        assert_eq!(plan.estimated_input_tokens, suffix_tokens);
        assert_eq!(plan.available_input_tokens, suffix_tokens);
    }

    #[test]
    fn keeps_every_message_when_all_of_them_fit() {
        let messages = vec![
            text_message(Role::User, "first"),
            text_message(Role::Assistant, "second"),
            text_message(Role::User, "third"),
        ];
        let caps = capabilities(1_000, 100);

        let plan = plan_context(&caps, None, &messages, &[]).unwrap();

        assert_eq!(plan.messages, messages);
        assert_eq!(plan.dropped_messages, 0);
        assert_eq!(plan.available_input_tokens, 900);
    }

    #[test]
    fn tool_call_and_all_consecutive_tool_results_are_one_group() {
        let old = text_message(Role::User, "drop this old turn");
        let call = tool_call_message("call-1");
        let first_result = tool_result_message("call-1", "first result");
        let second_result = tool_result_message("call-1", "second result");
        let messages = vec![
            old,
            call.clone(),
            first_result.clone(),
            second_result.clone(),
        ];
        let group_tokens = estimate_message_tokens(&call)
            + estimate_message_tokens(&first_result)
            + estimate_message_tokens(&second_result);
        let caps = capabilities(group_tokens, 0);

        let plan = plan_context(&caps, None, &messages, &[]).unwrap();

        assert_eq!(plan.messages, vec![call, first_result, second_result]);
        assert_eq!(plan.dropped_messages, 1);
        assert_eq!(plan.estimated_input_tokens, group_tokens);
    }

    #[test]
    fn latest_tool_group_is_not_split_to_fit_its_result() {
        let call = tool_call_message("call-1");
        let result = tool_result_message("call-1", "result");
        let result_only_tokens = estimate_message_tokens(&result);
        let caps = capabilities(result_only_tokens, 0);

        let error = plan_context(&caps, None, &[call, result], &[]).unwrap_err();

        assert!(matches!(
            &error,
            ContextPlanError::LatestGroupExceedsBudget { .. }
        ));
        assert!(error.to_string().contains("latest complete message group"));
    }

    #[test]
    fn rejects_a_latest_single_message_that_exceeds_the_budget() {
        let old = text_message(Role::User, "old");
        let latest = text_message(Role::User, "the newest message is too large");
        let caps = capabilities(estimate_message_tokens(&old), 0);

        let error = plan_context(&caps, None, &[old, latest], &[]).unwrap_err();

        match error {
            ContextPlanError::LatestGroupExceedsBudget {
                group_tokens,
                fixed_input_tokens,
                available_input_tokens,
            } => {
                assert_eq!(
                    group_tokens,
                    estimate_message_tokens(&text_message(
                        Role::User,
                        "the newest message is too large",
                    ))
                );
                assert_eq!(fixed_input_tokens, 0);
                assert_eq!(available_input_tokens, caps.max_context_tokens);
            }
            other => panic!("unexpected error: {other}"),
        }
    }

    #[test]
    fn media_and_file_references_ignore_data_url_length() {
        let huge_url = format!(
            "data:application/octet-stream;base64,{}",
            "A".repeat(50_000)
        );
        let image_with_short_url = ChatMessage::new(
            Role::User,
            vec![Part::Image {
                url: "https://example.com/a.png".to_owned(),
            }],
        );
        let image_with_data_url = ChatMessage::new(
            Role::User,
            vec![Part::Image {
                url: huge_url.clone(),
            }],
        );
        let video_with_data_url = ChatMessage::new(
            Role::User,
            vec![Part::Video {
                url: huge_url.clone(),
            }],
        );
        let file_with_data_url = ChatMessage::new(
            Role::User,
            vec![Part::File {
                name: "report.pdf".to_owned(),
                url: huge_url,
                mime: "application/pdf".to_owned(),
            }],
        );

        assert_eq!(
            estimate_message_tokens(&image_with_short_url),
            estimate_message_tokens(&image_with_data_url)
        );
        assert!(estimate_message_tokens(&image_with_data_url) < 1_000);
        assert!(estimate_message_tokens(&video_with_data_url) < 1_000);
        assert!(estimate_message_tokens(&file_with_data_url) < 1_000);
    }

    #[test]
    fn fixed_input_that_exceeds_the_budget_is_reported_clearly() {
        let caps = capabilities(10, 0);
        let system = "a system prompt that is much too large";

        let error = plan_context(&caps, Some(system), &[], &[]).unwrap_err();

        assert!(matches!(
            error,
            ContextPlanError::FixedInputExceedsBudget { .. }
        ));
        assert!(error.to_string().contains("system prompt and tools"));
    }

    #[test]
    fn empty_history_returns_fixed_input_estimate() {
        let caps = capabilities(100, 20);
        let system = "be concise";

        let plan = plan_context(&caps, Some(system), &[], &[]).unwrap();

        assert!(plan.messages.is_empty());
        assert_eq!(
            plan.estimated_input_tokens,
            estimate_system_tokens(Some(system))
        );
        assert_eq!(plan.available_input_tokens, 80);
        assert_eq!(plan.dropped_messages, 0);
    }
}
