/**
 * Real M1 payloads, mirroring the shapes `crates/gateway/src/routes.rs` and
 * `crates/types` serialise: `Session`, `Project`, `ModelInfo` (capabilities
 * copied from `crates/provider/src/capabilities.rs`), `Usage` and the two
 * error bodies the client maps to UI states (`429 quota_exceeded` and
 * `503 byok_disabled`).
 *
 * All ids are the zero UUID with a distinct suffix so nothing here points at
 * a real tenant, device or person.
 */
import type { ModelInfo, Project, Session, UsageSummary } from "./api";

export const PROJECT_ID = "00000000-0000-0000-0000-0000000000a1";
export const PROJECT_ID_SECOND = "00000000-0000-0000-0000-0000000000a2";

export const SESSION_ALPHA_ID = "00000000-0000-0000-0000-0000000000b1";
export const SESSION_BETA_ID = "00000000-0000-0000-0000-0000000000b2";

export const CREDENTIAL_ID = "00000000-0000-0000-0000-0000000000c1";

const CREATED_AT = "2023-11-14T22:13:20Z";
const UPDATED_AT = "2023-11-14T22:13:20Z";

export const SESSION_ALPHA: Session = {
  id: SESSION_ALPHA_ID,
  title: "已有会话",
  pinned: false,
  archived: false,
  project_id: null,
  created_at: CREATED_AT,
  updated_at: UPDATED_AT,
};

export const SESSION_BETA: Session = {
  id: SESSION_BETA_ID,
  title: "第二个会话",
  pinned: false,
  archived: false,
  project_id: PROJECT_ID,
  created_at: CREATED_AT,
  updated_at: UPDATED_AT,
};

export const PROJECT_ALPHA: Project = {
  id: PROJECT_ID,
  name: "研究项目",
  instructions: "回答尽量简短",
  default_model: null,
  visibility: "space",
  role: "owner",
  created_at: CREATED_AT,
};

export const PROJECT_BETA: Project = {
  id: PROJECT_ID_SECOND,
  name: "写作项目",
  instructions: "",
  default_model: null,
  visibility: "space",
  role: "owner",
  created_at: CREATED_AT,
};

export const MODEL_GPT4O: ModelInfo = {
  id: "gpt-4o",
  provider: "openai",
  display_name: "GPT-4o",
  capabilities: {
    tools: true,
    vision: true,
    reasoning: false,
    prompt_cache: true,
    max_context_tokens: 128000,
    max_output_tokens: 16384,
  },
};

export const MODEL_GPT4O_MINI: ModelInfo = {
  id: "gpt-4o-mini",
  provider: "openai",
  display_name: "GPT-4o mini",
  capabilities: {
    tools: true,
    vision: true,
    reasoning: false,
    prompt_cache: true,
    max_context_tokens: 128000,
    max_output_tokens: 16384,
  },
};

export const MODEL_CLAUDE_SONNET: ModelInfo = {
  id: "claude-sonnet-4-5",
  provider: "anthropic",
  display_name: "Claude Sonnet 4.5",
  capabilities: {
    tools: true,
    vision: true,
    reasoning: true,
    prompt_cache: true,
    max_context_tokens: 200000,
    max_output_tokens: 64000,
  },
};

export const MODEL_GEMINI_PRO: ModelInfo = {
  id: "gemini-2.5-pro",
  provider: "gemini",
  display_name: "Gemini 2.5 Pro",
  capabilities: {
    tools: true,
    vision: true,
    reasoning: true,
    prompt_cache: true,
    max_context_tokens: 1048576,
    max_output_tokens: 65536,
  },
};

export const MODELS: ModelInfo[] = [MODEL_GPT4O, MODEL_GPT4O_MINI, MODEL_CLAUDE_SONNET, MODEL_GEMINI_PRO];

export const USAGE_SUMMARY: UsageSummary = {
  input_tokens: 1234,
  output_tokens: 567,
  runs: 3,
};

/** `ApiError::new(StatusCode::TOO_MANY_REQUESTS, "quota_exceeded", ..)`. */
export const QUOTA_EXCEEDED_BODY = {
  code: "quota_exceeded",
  message: "daily run quota of 5 runs reached",
};

/** `ApiError::new(StatusCode::SERVICE_UNAVAILABLE, "byok_disabled", ..)`. */
export const BYOK_DISABLED_BODY = {
  code: "byok_disabled",
  message: "BYOK credentials are disabled: LANTING_MASTER_KEY is not configured",
};
