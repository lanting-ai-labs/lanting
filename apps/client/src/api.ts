import { Storage } from "nsh";

import {
  ACTIVE_SPACE_STORAGE_KEY,
  TOKEN_EXPIRES_AT_STORAGE_KEY,
  apiBaseUrl,
  ensureClientConfigLoaded,
} from "./config";
import type { FetchLike } from "./sse";
import { decodeTerminalFrame, encodeTerminalFrame } from "./terminal-frames";
import type { TerminalFrame } from "./terminal-frames";
import {
  loadAccessToken,
  loadRefreshToken,
  removeAccessToken,
  removeRefreshToken,
  storeAccessToken,
  storeRefreshToken,
  syncActiveAccountTokens,
} from "./vault";

export interface ApiOptions {
  signal?: AbortSignal;
  baseUrl?: string;
  fetchImpl?: FetchLike;
}

/** Page size used when loading more sessions. */
export const SESSION_PAGE_SIZE = 50;
const LOCKED_CHAT_HEADER = "X-Lanting-Locked-Chat";

let lockedChatUnlockToken: string | null = null;

/** Set or clear the in-memory unlock grant used for locked conversations. */
export function setLockedChatUnlockToken(token: string | null): void {
  lockedChatUnlockToken = token;
}

/** Return the current in-memory locked-chat unlock grant. */
export function getLockedChatUnlockToken(): string | null {
  return lockedChatUnlockToken;
}

export interface Session {
  id: string;
  title?: string | null;
  pinned?: boolean;
  archived?: boolean;
  temporary?: boolean;
  group_chat?: boolean;
  project_id?: string | null;
  created_at?: string;
  updated_at?: string;
}

export interface SessionDraft {
  session_id: string;
  text: string;
  updated_at?: string | null;
}

export interface LockedChatPinStatus {
  configured: boolean;
  locked_until?: string | null;
  attempts_remaining: number;
}

export interface LockedChatUnlockGrant {
  token: string;
  expires_at: string;
}

export interface ComposerPrediction {
  suggestion: string | null;
  model: string;
}

export interface SessionFamilyMember {
  id: string;
  title?: string | null;
  parent_session_id?: string | null;
  branch_point_message_id?: string | null;
  branch_point_index?: number | null;
  created_at?: string;
  updated_at?: string;
}

export interface SessionParticipant {
  user_id: string;
  display_name: string;
  email: string;
  role: "owner" | "member";
}

export interface MessageAuthor {
  message_id: string;
  user_id: string;
}

export interface SessionReadCursor {
  user_id: string;
  last_read_message_id: string;
  read_at: string;
}

export interface PulseItem {
  kind: "session" | "memory" | "task" | "tip" | string;
  title: string;
  detail: string;
  link?: string | null;
}

export interface PulseDigest {
  id: string;
  title: string;
  summary: string;
  items: PulseItem[];
  created_at: string;
  read_at?: string | null;
}

export interface NotificationItem {
  id: string;
  kind: string;
  title: string;
  body: string;
  link?: string | null;
  read_at?: string | null;
  created_at: string;
}

export interface ActivityItem {
  id: string;
  kind: string;
  title: string;
  detail: string;
  status: string;
  session_id?: string | null;
  run_id?: string | null;
  task_id?: string | null;
  link?: string | null;
  occurred_at: string;
  due_at?: string | null;
}

export interface Activity {
  working: ActivityItem[];
  done: ActivityItem[];
  watching: ActivityItem[];
  reminders: ActivityItem[];
}

export type MessageRole = "system" | "user" | "assistant" | "tool";

export type MessagePart =
  | { type: "text"; text: string }
  | { type: "reasoning"; text: string }
  | { type: "tool_call"; id: string; name: string; args: unknown }
  | { type: "tool_result"; id: string; content: string; is_error: boolean }
  | { type: "image"; url: string }
  | { type: "video"; url: string }
  | { type: "file"; name: string; url: string; mime: string }
  | { type: "attachment"; name: string; mime: string; text: string };

export interface Message {
  id: string;
  session_id: string;
  role: MessageRole;
  parts: MessagePart[];
  run_id?: string | null;
  created_at?: string;
}

export interface SessionTurn {
  number: number;
  message_id: string;
  preview: string;
  created_at: string;
}

export interface SessionTurnPage {
  total: number;
  turns: SessionTurn[];
}

export interface Project {
  id: string;
  name: string;
  instructions?: string;
  default_model?: string | null;
  repository_url?: string | null;
  visibility: "space" | "private";
  created_by_user_id?: string | null;
  role: "owner" | "editor" | "viewer";
  created_at?: string;
}

export interface ProjectMember {
  user_id: string;
  email: string;
  display_name: string;
  role: "owner" | "editor" | "viewer";
  created_at?: string;
}

export interface ProjectShare {
  id: string;
  project_id: string;
  expires_at?: string | null;
  revoked_at?: string | null;
  created_at?: string;
}

export interface CreatedProjectShare {
  share: ProjectShare;
  token: string;
  path: string;
}

export interface PublicProjectShare {
  id: string;
  name: string;
  instructions: string;
  default_model?: string | null;
  session_titles: string[];
  file_names: string[];
  expires_at?: string | null;
  created_at?: string;
}

export interface PublicOidcConfig {
  issuer: string;
  client_id: string;
  scopes: string;
}

export interface PublicSamlConfig {
  login_path: string;
  exchange_path: string;
  metadata_path: string;
}

export interface AuthConfig {
  mode: "oidc" | "saml" | "password" | "dev";
  password_login?: boolean;
  oidc?: PublicOidcConfig | null;
  saml?: PublicSamlConfig | null;
  features?: {
    experimental?: boolean;
  };
}

export interface Membership {
  space_id: string;
  space_name: string;
  space_description?: string;
  parent_space_id?: string | null;
  inherit_from_parent?: boolean;
  role: "owner" | "admin" | "member" | "viewer";
  created_at?: string;
}

export interface Me {
  user_id: string;
  email: string;
  display_name: string;
  tenant_id: string;
  memberships: Membership[];
  preferences?: Record<string, unknown>;
  must_change_password?: boolean;
  setup_completed?: boolean;
}

export interface BuilderProfile {
  display_name: string;
  website_url?: string | null;
  domain?: string | null;
  domain_verified: boolean;
  verification_token?: string | null;
  verification_record?: string | null;
  verification_value?: string | null;
  verified_at?: string | null;
  updated_at?: string | null;
}

export interface PublicProfileSite {
  id: string;
  slug: string;
  title: string;
  description: string;
  kind: Artifact["kind"];
  language: string;
  path: string;
  updated_at: string;
}

export interface PublicProfile {
  display_name: string;
  slug: string;
  bio: string;
  sites: PublicProfileSite[];
  updated_at: string;
}

export interface MyPublicProfile {
  display_name: string;
  slug?: string | null;
  bio: string;
  is_public: boolean;
  path?: string | null;
  sites: PublicProfileSite[];
  available_sites: PublicProfileSite[];
  updated_at?: string | null;
}

export interface Space {
  id: string;
  name: string;
  description?: string;
  parent_space_id?: string | null;
  inherit_from_parent?: boolean;
  created_at?: string;
}

export interface Member {
  user_id: string;
  email: string;
  display_name: string;
  role: Membership["role"];
  created_at?: string;
}

export interface Invitation {
  id: string;
  space_id: string;
  email: string;
  role: Membership["role"];
  expires_at: string;
  accepted_at?: string | null;
  revoked_at?: string | null;
  created_at?: string;
}

export interface CreatedInvitation {
  invitation: Invitation;
  token: string;
}

export interface AuditEvent {
  id: number;
  user_id?: string | null;
  action: string;
  resource: string;
  metadata: unknown;
  created_at?: string;
}

export interface ModelCapabilities {
  tools: boolean;
  vision: boolean;
  reasoning: boolean;
  prompt_cache: boolean;
  max_context_tokens: number;
  max_output_tokens: number;
}

export interface ModelInfo {
  id: string;
  provider: string;
  display_name: string;
  capabilities: ModelCapabilities;
  selector?: string;
  source?: "builtin" | "team" | "personal";
  config_id?: string;
  config_name?: string;
  credential_id?: string;
}

export interface ModelProviderOption {
  id: string;
  name: string;
}

export type ModelConfigScope = "team" | "personal";

export interface ModelConfigModel {
  id: string;
  display_name: string;
  capabilities: ModelCapabilities;
  roles?: Array<"chat" | "embedding" | "speech" | "transcription">;
  embedding_dimension?: number | null;
}

export interface ModelConfig {
  id: string;
  scope: ModelConfigScope;
  name: string;
  provider: string;
  base_url: string;
  models: ModelConfigModel[];
  created_at?: string;
  updated_at?: string;
}

export interface ModelConfigInput {
  scope?: ModelConfigScope;
  name: string;
  provider?: string;
  base_url: string;
  token?: string;
  models: ModelConfigModel[];
}

export type ModelServiceScope = "platform" | "team" | "personal";

export interface ModelService {
  id: string;
  scope: ModelServiceScope;
  name: string;
  provider: string;
  base_url: string;
  models: ModelConfigModel[];
  can_manage: boolean;
  created_at?: string;
  updated_at?: string;
}

export interface ModelServiceInput {
  scope: ModelServiceScope;
  name: string;
  provider: string;
  base_url: string;
  api_key: string;
  models: ModelConfigModel[];
}

export interface SkillFile {
  path: string;
  kind: "text" | "image" | "pdf" | "binary";
  mime: string;
  size_bytes: number;
  sha256: string;
}

export interface SkillFileContent extends SkillFile {
  revision: number;
  created_at: string;
  content?: string;
  content_base64?: string;
}

export interface FeishuBot {
  id: string;
  connector_id: string;
  space_id: string;
  agent_id: string | null;
  app_id: string;
  allowed_modes: Array<"request" | "approve_for_me">;
  enabled: boolean;
  created_at: string;
  updated_at: string;
}

export interface PlatformSpace {
  tenant_id: string;
  tenant_name: string;
  space_id: string;
  space_name: string;
  admin_count: number;
  member_count: number;
  created_at: string;
}

export interface PlatformMember {
  tenant_id: string;
  space_id: string;
  user_id: string;
  email: string;
  display_name: string;
  role: "admin" | "member" | "viewer";
  created_at: string;
}

export interface FetchModelsInput {
  base_url: string;
  token?: string;
  config_id?: string;
}

export interface UsageSummary {
  input_tokens: number;
  output_tokens: number;
  runs: number;
}

export interface UsageModelSlice {
  provider: string;
  model: string;
  input_tokens: number;
  output_tokens: number;
  runs: number;
}

export interface UsageDaySlice {
  date: string;
  input_tokens: number;
  output_tokens: number;
  runs: number;
}

export interface UsageMemberSlice {
  user_id?: string | null;
  display_name: string;
  email: string;
  input_tokens: number;
  output_tokens: number;
  runs: number;
}

export interface UsageBreakdown {
  total: UsageSummary;
  by_model: UsageModelSlice[];
  by_day: UsageDaySlice[];
  by_member: UsageMemberSlice[];
}

export interface Credential {
  id: string;
  provider: string;
  base_url: string;
  label?: string;
  created_at?: string;
}

export interface Pat {
  id: string;
  name: string;
  scopes: string[];
  created_at?: string;
  revoked_at?: string | null;
  token?: string;
}

export type ServiceAccountRole = "owner" | "admin" | "member" | "viewer";

export interface ServiceAccount {
  id: string;
  name: string;
  role: ServiceAccountRole;
  enabled: boolean;
  created_by_user_id?: string | null;
  created_at?: string;
  updated_at?: string;
}

export interface ServiceAccountToken {
  id: string;
  service_account_id: string;
  name: string;
  scopes: string[];
  expires_at: string;
  created_by_user_id?: string | null;
  created_at?: string;
  revoked_at?: string | null;
  token?: string;
}

export type ImportSource =
  | "claude-code"
  | "claude-cowork"
  | "cursor"
  | "lanting"
  | "generic";

export interface ImportCounts {
  custom_instructions: number;
  projects: number;
  chats: number;
  messages: number;
  memories: number;
  prompts: number;
  skills: number;
  mcp_servers: number;
  hooks: number;
  agents: number;
}

export interface WorkspaceImportPreview {
  source: string;
  counts: ImportCounts;
  conflicts: string[];
  warnings: string[];
  needs_setup: string[];
}

export interface WorkspaceImportResult {
  source: string;
  imported: ImportCounts;
  skipped: ImportCounts;
  warnings: string[];
  needs_setup: string[];
  project_ids: string[];
  session_ids: string[];
  agent_ids: string[];
}

export interface ImportScanSession {
  key: string;
  title: string;
  source: string;
  path: string;
  message_count: number;
  preview: string;
}

export interface Run {
  id: string;
  session_id?: string;
  status?: string;
  created_at?: string;
}

export interface GroupMessageResponse {
  message: Message | null;
  run: Run | null;
}

export interface RunTreeNode {
  id: string;
  parent_run_id?: string | null;
  session_id: string;
  status: string;
  model: string;
  budget: unknown;
  error?: unknown;
  created_at?: string;
  finished_at?: string | null;
}

export type ApprovalStatus = "pending" | "approved" | "denied";

export interface Approval {
  id: string;
  run_id: string;
  tool_call_id: string;
  tool_name: string;
  args: unknown;
  status: ApprovalStatus;
  created_at?: string;
  decided_at?: string | null;
}

export type DocumentStatus = "pending" | "indexing" | "ready" | "failed";

export interface Collection {
  id: string;
  project_id?: string | null;
  name: string;
  created_at?: string;
}

export interface Document {
  id: string;
  collection_id?: string | null;
  name: string;
  mime: string;
  byte_size: number;
  object_key?: string | null;
  status: DocumentStatus;
  error?: string | null;
  created_at?: string;
}

export type UserFileKind = "text" | "image" | "document" | "audio" | "video";

export interface UserFile {
  id: string;
  name: string;
  mime: string;
  kind: UserFileKind;
  byte_size: number;
  created_at?: string;
}

export interface UserFileExport {
  file_id: string;
  filename: string;
  mime: string;
  path: string;
  expires_at: string;
}

export interface SearchHit {
  chunk_id: string;
  document_id: string;
  document_name: string;
  content: string;
  page?: number | null;
  char_offset: number;
  score: number;
}

export interface WorkspaceSearch {
  query: string;
  sessions: Session[];
  projects: Project[];
  artifacts: Artifact[];
  files: UserFile[];
  documents: Document[];
  knowledge: SearchHit[];
}

export interface Citation {
  chunk_id: string;
  document_id: string;
  document_name: string;
  content: string;
  page?: number | null;
  char_offset: number;
}

export type MemoryScope = "user" | "space" | "project";

export interface Memory {
  id: string;
  scope: MemoryScope;
  content: string;
  pinned: boolean;
  project_id?: string | null;
  user_id?: string | null;
  source_session_id?: string | null;
  source_message_id?: string | null;
  created_at?: string;
  updated_at?: string;
}

export type AgentVisibility = "private" | "team";

export interface Agent {
  id: string;
  name: string;
  role?: string;
  description: string;
  system_prompt: string;
  model: string;
  tools: string[];
  skills: string[];
  mcp_server_ids?: string[];
  budget: unknown;
  conversation_starters: string[];
  knowledge_collection_ids: string[];
  actions: AgentAction[];
  version: number;
  enabled: boolean;
  visibility?: AgentVisibility;
  created_by_user_id?: string | null;
  created_at?: string;
  updated_at?: string;
}

export interface AgentDraft {
  name: string;
  description: string;
  system_prompt: string;
  conversation_starters: string[];
  model: string;
}

export interface AgentVersion {
  agent_id: string;
  version: number;
  name: string;
  role?: string;
  description: string;
  system_prompt: string;
  model: string;
  tools: string[];
  skills: string[];
  mcp_server_ids?: string[];
  budget: unknown;
  conversation_starters: string[];
  knowledge_collection_ids: string[];
  actions: AgentAction[];
  visibility?: AgentVisibility;
  created_by_user_id?: string | null;
  created_at?: string;
}

export type AgentActionAuthType = "none" | "bearer" | "api_key" | "oauth";

export interface AgentActionParameter {
  name: string;
  location: "path" | "query" | "header";
  description?: string | null;
  required?: boolean;
  schema?: unknown;
}

export interface AgentAction {
  name: string;
  description: string;
  method: string;
  url: string;
  parameters: AgentActionParameter[];
  request_body?: unknown;
  request_body_required?: boolean;
  auth_type: AgentActionAuthType;
  auth_name?: string | null;
  auth_location?: "header" | "query" | null;
  has_auth_secret: boolean;
  oauth_authorization_url?: string | null;
  oauth_token_url?: string | null;
  oauth_client_id?: string | null;
  has_oauth_client_secret: boolean;
  oauth_scopes: string[];
  oauth_token_exchange_method?: "default" | "basic" | null;
  oauth_connected: boolean;
}

export interface AgentActionInput {
  name: string;
  description?: string;
  method: string;
  url: string;
  parameters?: AgentActionParameter[];
  request_body?: unknown;
  request_body_required?: boolean;
  auth_type?: AgentActionAuthType;
  auth_name?: string;
  auth_location?: "header" | "query";
  auth_secret?: string;
  clear_auth_secret?: boolean;
  oauth_authorization_url?: string;
  oauth_token_url?: string;
  oauth_client_id?: string;
  oauth_client_secret?: string;
  oauth_scopes?: string[];
  oauth_token_exchange_method?: "default" | "basic";
  clear_oauth_client_secret?: boolean;
}

export interface AgentActionOAuthStart {
  authorization_url: string;
  expires_at: string;
}

export interface AgentShare {
  id: string;
  agent_id: string;
  expires_at?: string | null;
  revoked_at?: string | null;
  created_at?: string;
}

export interface CreatedAgentShare {
  share: AgentShare;
  token: string;
  path: string;
}

export interface PublicAgentShare {
  id: string;
  name: string;
  description: string;
  conversation_starters: string[];
  model: string;
  tools: string[];
  skills: string[];
  actions: string[];
  version: number;
  expires_at?: string | null;
  created_at?: string;
}

export interface McpServer {
  id: string;
  name: string;
  transport: "http" | "stdio";
  endpoint?: string | null;
  command?: string | null;
  args?: unknown;
  has_bearer: boolean;
  oauth_enabled: boolean;
  oauth_connected: boolean;
  oauth_connections: McpOAuthConnection[];
  oauth_default_connection_id?: string | null;
  oauth_expires_at?: string | null;
  oauth_scope?: string | null;
  allowed_tools: string[];
  approval_policy: "auto" | "ask" | "deny";
  enabled: boolean;
  created_at?: string;
  updated_at?: string;
}

export interface McpOAuthConnection {
  id: string;
  label: string;
  account_hint: string;
  is_default: boolean;
  expires_at?: string | null;
  scope?: string | null;
  connected_at?: string | null;
}

export interface GitHubConnection {
  connected: boolean;
  login?: string | null;
  display_name?: string | null;
  avatar_url?: string | null;
  base_url?: string | null;
  created_at?: string | null;
  updated_at?: string | null;
}

export interface GitLabConnection {
  connected: boolean;
  login?: string | null;
  display_name?: string | null;
  avatar_url?: string | null;
  base_url?: string | null;
  created_at?: string | null;
  updated_at?: string | null;
}

export type AgentHookEvent =
  | "SessionStart"
  | "UserPromptSubmit"
  | "PreToolUse"
  | "PostToolUse"
  | "Stop";

export type AgentHookHandlerType = "mcp_tool" | "command";

export interface AgentHook {
  id: string;
  name: string;
  event: AgentHookEvent;
  matcher: string;
  handler_type: AgentHookHandlerType;
  server_name?: string | null;
  tool_name?: string | null;
  command?: string | null;
  input_template: Record<string, unknown>;
  timeout_secs: number;
  enabled: boolean;
  created_by_user_id: string;
  created_at: string;
  updated_at: string;
}

export interface AgentHookInput {
  name: string;
  event: AgentHookEvent;
  matcher?: string;
  handler_type?: AgentHookHandlerType;
  server_name?: string;
  tool_name?: string;
  command?: string;
  input_template?: Record<string, unknown>;
  timeout_secs?: number;
  enabled?: boolean;
}

export interface CreateMcpServerInput {
  name: string;
  transport: "http" | "stdio";
  endpoint?: string;
  command?: string;
  args?: string[];
  bearer?: string;
  oauth_enabled?: boolean;
  oauth_client_id?: string;
  allowed_tools?: string[];
  approval_policy?: "auto" | "ask" | "deny";
  enabled?: boolean;
}

export interface McpOAuthStart {
  authorization_url: string;
  expires_at: string;
}

export interface UpdateMcpServerInput {
  endpoint?: string;
  command?: string;
  args?: string[];
  allowed_tools?: string[];
  approval_policy?: "auto" | "ask" | "deny";
  enabled?: boolean;
  oauth_enabled?: boolean;
}

export interface Skill {
  id: string;
  name: string;
  description: string;
  version: string;
  body: string;
  scripts: string[];
  assets: string[];
  source_url?: string | null;
  enabled: boolean;
  created_at?: string;
  updated_at?: string;
}

export interface WorkspacePlugin {
  id: string;
  plugin_id: string;
  name: string;
  version: string;
  description: string;
  manifest_url?: string | null;
  manifest?: Record<string, unknown>;
  enabled: boolean;
  created_at?: string;
  updated_at?: string;
}

export interface TeamConfig {
  space: Space;
  parent_space_id?: string | null;
  inherit_from_parent: boolean;
  ancestors: Space[];
  default_model?: string | null;
  allowed_models: string[];
  workspace_instructions: string;
  models: ModelInfo[];
  mcp_servers: McpServer[];
  skills: Skill[];
  plugins: WorkspacePlugin[];
}

export interface SpaceSettings {
  allowed_models: string[];
  allowed_ip_cidrs?: string[];
  agent_store_browsing_enabled?: boolean;
  agent_store_publishing_enabled?: boolean;
  default_model?: string | null;
  embedding_model?: string | null;
  speech_model?: string | null;
  transcription_model?: string | null;
  workspace_instructions?: string;
  retention_days?: number | null;
  run_quota_per_day?: number | null;
  member_run_quota_per_day?: number | null;
  legal_hold?: boolean;
  legal_hold_reason?: string;
  legal_hold_updated_at?: string | null;
  updated_at?: string;
}

export type WorkspaceDomainRole = "member" | "viewer";

export interface WorkspaceDomain {
  id: string;
  domain: string;
  auto_join_role: WorkspaceDomainRole;
  verified: boolean;
  verification_token?: string | null;
  verification_record?: string | null;
  verification_value?: string | null;
  verified_at?: string | null;
  created_at: string;
  updated_at: string;
}

export interface AuditWebhook {
  configured: boolean;
  enabled: boolean;
  endpoint?: string | null;
  secret_configured: boolean;
  secret?: string | null;
  updated_at?: string | null;
  last_delivery_at?: string | null;
  last_error?: string | null;
  consecutive_failures: number;
}

export interface AgentTemplate {
  id: string;
  name: string;
  description: string;
  agents: Array<{
    name: string;
    role: string;
    model: string;
    system_prompt: string;
    tools: string[];
    budget?: unknown;
  }>;
}

export type AgentStoreCategory =
  | "productivity"
  | "writing"
  | "research"
  | "programming"
  | "education"
  | "lifestyle"
  | "data"
  | "sales"
  | "other";

export interface AgentStoreListing {
  id: string;
  name: string;
  role?: string;
  description: string;
  creator_name: string;
  creator_website?: string | null;
  creator_domain?: string | null;
  creator_domain_verified: boolean;
  category: AgentStoreCategory;
  tags: string[];
  model: string;
  tools: string[];
  skills: string[];
  mcp_servers?: string[];
  conversation_starters: string[];
  actions: string[];
  version: number;
  install_count: number;
  run_count: number;
  published: boolean;
  installed: boolean;
  installed_version?: number | null;
  update_available?: boolean;
  favorited: boolean;
  published_at?: string;
  updated_at?: string;
}

export interface AgentUpdatePreview {
  agent_id: string;
  current_version: number;
  incoming_version: number;
  changes: Array<{
    field: string;
    current: unknown;
    incoming: unknown;
    locally_modified: boolean;
  }>;
}

export interface AgentStoreAnalyticsDay {
  day: string;
  installs: number;
  runs: number;
}

export interface AgentStoreAnalytics {
  listing_id: string;
  installs_total: number;
  runs_total: number;
  days: number;
  daily: AgentStoreAnalyticsDay[];
}

export interface AgentStoreQuery {
  q?: string;
  category?: AgentStoreCategory;
  sort?: "popular" | "newest";
  limit?: number;
  offset?: number;
  favorites?: boolean;
}

export interface AgentStorePolicy {
  browsing_enabled: boolean;
  publishing_enabled: boolean;
}

export interface PromptTemplate {
  id: string;
  title: string;
  body: string;
  created_at?: string;
  updated_at?: string;
}

export type ReasoningEffort = "minimal" | "low" | "medium" | "high";
export type PermissionMode = "request" | "approve_for_me" | "full_access";

export interface CreateRunOptions extends ApiOptions {
  /** `provider:id` or plain model id; omitted uses the project/server default. */
  model?: string | null;
  /** Text files and images attached to this turn. */
  attachments?: RunAttachment[];
  /** Custom agent (GPT) to run as; omitted uses the general assistant. */
  agentId?: string | null;
  /** How much reasoning effort a reasoning model should spend. */
  reasoningEffort?: ReasoningEffort | null;
  /** Run-level approval mode for tool calls. */
  permissionMode?: PermissionMode | null;
  /** `search` forces web search; `study` tutors; `code` codes; `shopping` compares products. */
  mode?: "chat" | "search" | "study" | "code" | "shopping" | "plan" | "goal" | null;
  /** Existing goal advanced by a goal-mode run. */
  goalId?: string | null;
  /** Per-run MCP OAuth account overrides. */
  mcpAccounts?: Array<{ server_id: string; connection_id: string }>;
  /** Knowledge collections explicitly scoped to this run. */
  knowledgeCollectionIds?: string[];
  /** Maximum tool-loop steps; `0` or omitted removes the limit. */
  maxSteps?: number | null;
  /** Device-local project folder used by the local computer. */
  workspaceRoot?: string | null;
}

export interface PlanStep {
  id: string;
  position: number;
  title: string;
  detail: string;
  completion_criteria: string;
  checkpoint: boolean;
}

export interface Plan {
  id: string;
  session_id: string;
  source_run_id?: string | null;
  title: string;
  objective: string;
  assumptions: string[];
  status: "draft" | "confirmed";
  version: number;
  confirmed_at?: string | null;
  created_at: string;
  updated_at: string;
  steps: PlanStep[];
}

export interface PlanInput {
  title: string;
  objective: string;
  assumptions: string[];
  steps: Array<Omit<PlanStep, "id" | "position">>;
}

export interface GoalStep {
  id: string;
  position: number;
  title: string;
  detail: string;
  completion_criteria: string;
  checkpoint: boolean;
  status: "pending" | "in_progress" | "completed" | "blocked" | "skipped";
  evidence: unknown[];
  started_at?: string | null;
  completed_at?: string | null;
}

export interface GoalEvent {
  id: number;
  actor_user_id?: string | null;
  kind: string;
  payload: unknown;
  created_at: string;
}

export interface Goal {
  id: string;
  session_id: string;
  source_plan_id?: string | null;
  title: string;
  objective: string;
  completion_criteria: string;
  status:
    | "proposed"
    | "active"
    | "paused"
    | "waiting_user"
    | "awaiting_completion"
    | "completed"
    | "cancelled";
  pause_reason?: string | null;
  acting_user_id?: string | null;
  active_run_id?: string | null;
  started_at?: string | null;
  finished_at?: string | null;
  created_at: string;
  updated_at: string;
  steps: GoalStep[];
  events: GoalEvent[];
}

export interface GoalInput {
  title: string;
  objective: string;
  completion_criteria: string;
  steps: Array<Omit<GoalStep, "id" | "position" | "status" | "evidence" | "started_at" | "completed_at">>;
}

export interface GoalRunOptions extends ApiOptions {
  model?: string | null;
  agentId?: string | null;
  reasoningEffort?: ReasoningEffort | null;
  permissionMode?: PermissionMode | null;
  maxSteps?: number | null;
  workspaceRoot?: string | null;
  mcpAccounts?: Array<{ server_id: string; connection_id: string }>;
  knowledgeCollectionIds?: string[];
}

export type RunAttachment =
  | { type: "text"; name: string; mime: string; text: string }
  | { type: "image"; name: string; mime: string; url: string }
  | { type: "document"; name: string; mime: string; data_base64: string }
  | { type: "audio"; name: string; mime: string; data_base64: string }
  | { type: "video"; name: string; mime: string; data_base64: string }
  | { type: "file"; file_id: string };

export type FeedbackRating = "up" | "down";

export interface MessageFeedback {
  message_id: string;
  rating: FeedbackRating;
  reason: string;
  updated_at?: string;
}

export interface SessionShare {
  id: string;
  session_id: string;
  expires_at?: string | null;
  revoked_at?: string | null;
  created_at?: string;
}

export interface CreatedSessionShare {
  share: SessionShare;
  token: string;
  path: string;
}

export interface SessionBranch {
  session: Session;
  run: Run;
}

export interface ScheduledTask {
  id: string;
  name: string;
  prompt: string;
  model?: string | null;
  project_id?: string | null;
  session_id?: string | null;
  agent_id?: string | null;
  source_kind?: "task" | "connector";
  schedule_kind:
    | "once"
    | "interval"
    | "daily"
    | "weekdays"
    | "weekly"
    | "monthly"
    | "webhook";
  interval_minutes?: number | null;
  timezone: string;
  run_time?: string | null;
  weekdays: number[];
  day_of_month?: number | null;
  run_at?: string | null;
  enabled: boolean;
  last_run_at?: string | null;
  next_run_at?: string | null;
  last_run_id?: string | null;
  webhook_configured?: boolean;
  webhook_last_triggered_at?: string | null;
  created_at?: string;
  updated_at?: string;
}

export interface TaskWebhook {
  task_id: string;
  configured: boolean;
  created_at?: string | null;
  last_triggered_at?: string | null;
}

export interface CreatedTaskWebhook {
  webhook: TaskWebhook;
  token: string;
  path: string;
}

export interface TaskShare {
  id: string;
  task_id: string;
  expires_at?: string | null;
  revoked_at?: string | null;
  created_at?: string;
}

export interface CreatedTaskShare {
  share: TaskShare;
  token: string;
  path: string;
}

export interface PublicTaskShare {
  id: string;
  name: string;
  prompt: string;
  model?: string | null;
  schedule_kind: ScheduledTask["schedule_kind"];
  interval_minutes?: number | null;
  timezone: string;
  run_time?: string | null;
  weekdays: number[];
  day_of_month?: number | null;
  run_at?: string | null;
  expires_at?: string | null;
  created_at?: string;
}

export interface CreateScheduledTaskInput {
  name: string;
  prompt: string;
  schedule_kind: ScheduledTask["schedule_kind"];
  interval_minutes?: number;
  timezone: string;
  run_time?: string;
  weekdays?: number[];
  day_of_month?: number;
  run_at?: string;
  model?: string | null;
  project_id?: string | null;
  session_id?: string | null;
  enabled?: boolean;
}

export interface ConnectorInput {
  name: string;
  prompt: string;
  agent_id?: string | null;
  model?: string | null;
  project_id?: string | null;
  enabled?: boolean;
}

export interface CreatedConnector {
  connector: ScheduledTask;
  webhook: CreatedTaskWebhook;
}

export interface UpdateScheduledTaskInput {
  name?: string;
  prompt?: string;
  schedule_kind?: ScheduledTask["schedule_kind"];
  interval_minutes?: number;
  timezone?: string;
  run_time?: string;
  weekdays?: number[];
  day_of_month?: number;
  run_at?: string;
  model?: string | null;
  enabled?: boolean;
}

export interface Artifact {
  id: string;
  session_id: string;
  run_id?: string | null;
  message_id?: string | null;
  title: string;
  kind: "document" | "code" | "presentation";
  language: string;
  content: string;
  version: number;
  created_at?: string;
  updated_at?: string;
}

export interface CreateArtifactInput {
  title: string;
  kind?: "document" | "code" | "presentation";
  language?: string;
  content: string;
  message_id?: string | null;
}

export interface UpdateArtifactInput {
  title?: string;
  language?: string;
  content?: string;
}

export interface ArtifactVersion {
  version: number;
  title: string;
  language: string;
  content: string;
  created_by_user_id?: string | null;
  created_at?: string;
}

export interface ArtifactComment {
  id: string;
  artifact_id: string;
  user_id: string;
  author_name: string;
  body: string;
  resolved: boolean;
  resolved_by_user_id?: string | null;
  resolved_at?: string | null;
  created_at?: string;
  updated_at?: string;
}

export interface CreateArtifactCommentResult {
  comment: ArtifactComment;
  triggered_run_id?: string | null;
}

export interface ArtifactShare {
  id: string;
  artifact_id: string;
  expires_at?: string | null;
  revoked_at?: string | null;
  created_at?: string;
}

export interface CreatedArtifactShare {
  share: ArtifactShare;
  token: string;
  path: string;
}

export interface ArtifactExport {
  artifact_id: string;
  format: "original" | "json";
  filename: string;
  mime: string;
  path: string;
  expires_at: string;
}

export interface PublicArtifactShare {
  id: string;
  title: string;
  kind: "document" | "code" | "presentation";
  language: string;
  content: string;
  version: number;
  expires_at?: string | null;
  created_at?: string;
}

export interface ImportedArtifactShare {
  session: Session;
  artifact: Artifact;
}

export interface Site {
  id: string;
  artifact_id: string;
  slug: string;
  title: string;
  description: string;
  kind: Artifact["kind"];
  language: string;
  artifact_version: number;
  path: string;
  published_at: string;
  created_at: string;
  updated_at: string;
}

export interface PublicSite {
  id: string;
  slug: string;
  title: string;
  description: string;
  kind: Artifact["kind"];
  language: string;
  artifact_version: number;
  content: string;
  published_at: string;
  updated_at: string;
}

export interface PublishSiteInput {
  title?: string;
  description?: string;
}

export type ComputerState = "provisioning" | "ready" | "idle" | "suspended" | "destroyed";

export interface Computer {
  id: string;
  name: string;
  state: ComputerState;
  image: string;
  cpu_limit: number;
  memory_mb: number;
  expires_at?: string | null;
  created_at?: string;
}

export interface CreateComputerInput {
  name?: string;
  image?: string;
  cpu_limit?: number;
  memory_mb?: number;
  environment_id?: string;
}

export interface EnvironmentProfile {
  id: string;
  space_id?: string;
  name: string;
  description: string;
  image: string;
  cpu_limit: number;
  memory_mb: number;
  install_script: string;
  start_script: string;
  env_vars?: Record<string, string>;
  required_secrets?: string[];
  network_secrets?: string[];
  vpn_secret?: string | null;
  allowed_hosts?: string[];
  published: boolean;
  visibility: "private" | "space";
  created_by_user_id?: string | null;
  can_edit?: boolean;
  created_at?: string;
  updated_at?: string;
}

export interface EnvironmentProfileInput {
  name?: string;
  description?: string;
  image?: string;
  cpu_limit?: number;
  memory_mb?: number;
  install_script?: string;
  start_script?: string;
  env_vars?: Record<string, string>;
  required_secrets?: string[];
  network_secrets?: string[];
  vpn_secret?: string | null;
  allowed_hosts?: string[];
  published?: boolean;
  visibility?: "private" | "space";
}

export interface EnvironmentSecret {
  id: string;
  name: string;
  created_at?: string;
  updated_at?: string;
}

export interface FsEntry {
  name: string;
  kind: "file" | "directory" | "other";
  size: number;
}

export interface FsListing {
  path: string;
  entries: FsEntry[];
}

export interface FsContent {
  path: string;
  content: string;
  size: number;
}

export interface ExecResult {
  stdout: string;
  stderr: string;
  exit_code: number | null;
  stdout_truncated: boolean;
  stderr_truncated: boolean;
}

export interface ComputerTerminalHandlers {
  onFrame: (frame: TerminalFrame) => void;
  onOpen?: () => void;
  onClose?: (info: { code: number; reason: string; clean: boolean }) => void;
  onError?: (error: unknown) => void;
}

export interface ComputerTerminalConnection {
  readonly url: string;
  send(frame: TerminalFrame): void;
  close(code?: number, reason?: string): void;
}

export interface ComputerTerminalOptions extends ApiOptions {
  /** Overrides the global `WebSocket` constructor (tests). */
  socketFactory?: (url: string) => WebSocket;
}

export interface ListSessionsOptions extends ApiOptions {
  projectId?: string | null;
  archived?: boolean;
  limit?: number;
  offset?: number;
}

export interface CreateSessionOptions extends ApiOptions {
  projectId?: string | null;
  temporary?: boolean;
  groupChat?: boolean;
  participantUserIds?: string[];
}

export interface SearchSessionsOptions extends ApiOptions {
  projectId?: string | null;
  limit?: number;
  offset?: number;
}

export interface ListMessagesOptions extends ApiOptions {
  /** Return messages strictly older than this message id. */
  before?: string;
}

export interface UpdateSessionInput {
  title?: string;
  pinned?: boolean;
  archived?: boolean;
  /** `null` detaches the session from its project; omitted leaves it alone. */
  project_id?: string | null;
}

export interface CreateProjectInput {
  name: string;
  instructions?: string;
  default_model?: string | null;
  repository_url?: string | null;
  visibility?: "space" | "private";
}

export interface UpdateProjectInput {
  name?: string;
  instructions?: string;
  /** `null` clears the default model; omitted leaves it alone. */
  default_model?: string | null;
  /** `null` clears the repository URL; omitted leaves it alone. */
  repository_url?: string | null;
  visibility?: "space" | "private";
}

export interface UpdateMeInput {
  display_name?: string;
  preferences?: Record<string, unknown>;
}

export interface CreateCredentialInput {
  provider: string;
  base_url?: string;
  label?: string;
  api_key: string;
}

export interface UsageOptions extends ApiOptions {
  /** Start of the window as an RFC 3339 timestamp. */
  from?: string;
  /** End of the window as an RFC 3339 timestamp. */
  to?: string;
}

export interface CreateCollectionInput {
  name: string;
  project_id?: string | null;
}

export interface ListCollectionsOptions extends ApiOptions {
  /** Narrows the listing to collections of one project. */
  projectId?: string | null;
}

export interface ListDocumentsOptions extends ApiOptions {
  /** Narrows the listing to one collection. */
  collectionId?: string | null;
  /** Narrows the listing to documents of one project's collections. */
  projectId?: string | null;
}

export interface CreateDocumentInput {
  /** Collection the document is filed into; omitted leaves it unfiled. */
  collection_id?: string | null;
  name: string;
  /** Supported text or office MIME type. */
  mime: string;
  content?: string;
  /** Presigned-upload object key; mutually exclusive with inline content. */
  object_key?: string;
  byte_size?: number;
}

export interface DocumentUpload {
  object_key: string;
  upload_url: string;
  expires_in: number;
}

export interface SearchKnowledgeOptions extends ApiOptions {
  /** Narrows the search to one collection. */
  collectionId?: string | null;
  /** Narrows the search to one project's files. */
  projectId?: string | null;
  /** How many hits to return (server default 10, capped server-side). */
  topK?: number;
}

/** An API failure: HTTP status (0 when no request was made) and a stable code. */
export class ApiError extends Error {
  readonly status: number;
  readonly code: string;

  constructor(message: string, status: number, code = "ERR_API") {
    super(message);
    this.name = "ApiError";
    this.status = status;
    this.code = code;
  }
}

/** Whether `error` is an HTTP 401 from the gateway. */
export function isUnauthorized(error: unknown): boolean {
  return error instanceof ApiError && error.status === 401;
}

/** Whether `error` is an HTTP 403 from the gateway. */
export function isForbidden(error: unknown): boolean {
  return error instanceof ApiError && error.status === 403;
}

/** Whether `error` is an HTTP 404 from the gateway. */
export function isNotFound(error: unknown): boolean {
  return error instanceof ApiError && error.status === 404;
}

/** Whether `error` is the daily-quota 429 (`code: "quota_exceeded"`). */
export function isQuotaExceeded(error: unknown): boolean {
  return error instanceof ApiError && error.status === 429 && error.code === "quota_exceeded";
}

/** Whether `error` is the computer-quota 409 (`code: "computer_quota_exceeded"`). */
export function isComputerQuotaExceeded(error: unknown): boolean {
  return (
    error instanceof ApiError &&
    error.status === 409 &&
    error.code === "computer_quota_exceeded"
  );
}

/** Read the bearer token from the platform vault. */
export async function readToken(): Promise<string | null> {
  const token = await loadAccessToken();
  if (!token) return refreshAccessToken(null);
  const rawExpiry = await Storage.getItem(TOKEN_EXPIRES_AT_STORAGE_KEY);
  if (rawExpiry) {
    const expiresAt = Number(rawExpiry);
    if (Number.isFinite(expiresAt) && expiresAt <= Date.now()) {
      return refreshAccessToken(token);
    }
  }
  return token;
}

let pendingRefresh: Promise<string | null> | null = null;

function refreshAccessToken(expiredToken: string | null): Promise<string | null> {
  if (pendingRefresh) return pendingRefresh;
  const pending = (async (): Promise<string | null> => {
    if (expiredToken) await removeAccessToken();
    await Storage.removeItem(TOKEN_EXPIRES_AT_STORAGE_KEY);
    const refreshToken = await loadRefreshToken();
    if (!refreshToken) return null;
    try {
      const config = await getAuthConfig();
      if (!config.oidc) return null;
      const issuer = config.oidc.issuer.replace(/\/+$/, "");
      const discoveryResponse = await fetch(`${issuer}/.well-known/openid-configuration`, {
        headers: { Accept: "application/json" },
      });
      if (!discoveryResponse.ok) throw new Error("OIDC discovery failed");
      const discovery = (await discoveryResponse.json()) as { token_endpoint?: string };
      if (!discovery.token_endpoint) throw new Error("OIDC token endpoint is missing");
      const body = new URLSearchParams({
        grant_type: "refresh_token",
        client_id: config.oidc.client_id,
        refresh_token: refreshToken,
      });
      const response = await fetch(discovery.token_endpoint, {
        method: "POST",
        headers: {
          Accept: "application/json",
          "Content-Type": "application/x-www-form-urlencoded",
        },
        body,
      });
      if (!response.ok) throw new Error(`OIDC refresh failed (HTTP ${response.status})`);
      const token = (await response.json()) as {
        access_token?: string;
        refresh_token?: string;
        expires_in?: number;
      };
      if (!token.access_token) throw new Error("OIDC refresh omitted access_token");
      await storeAccessToken(token.access_token);
      if (token.refresh_token) await storeRefreshToken(token.refresh_token);
      await syncActiveAccountTokens();
      if (token.expires_in) {
        await Storage.setItem(
          TOKEN_EXPIRES_AT_STORAGE_KEY,
          String(Date.now() + token.expires_in * 1000),
        );
      }
      return token.access_token;
    } catch {
      // A concurrent login may have stored a fresh token while refreshing.
      const latest = await loadAccessToken().catch(() => null);
      if (!latest || latest === expiredToken) {
        await Promise.all([removeAccessToken(), removeRefreshToken()]);
        await Storage.removeItem(TOKEN_EXPIRES_AT_STORAGE_KEY);
      }
      return null;
    }
  })();
  pendingRefresh = pending;
  return pending.finally(() => {
    if (pendingRefresh === pending) pendingRefresh = null;
  });
}

/** Store the bearer token in the platform vault. */
export function writeToken(token: string): Promise<void> {
  return storeAccessToken(token);
}

/** Remove the bearer token from the platform vault. */
export function clearToken(): Promise<void> {
  return removeAccessToken();
}

function defaultCode(status: number): string {
  switch (status) {
    case 401:
      return "unauthorized";
    case 403:
      return "forbidden";
    case 404:
      return "not_found";
    case 429:
      return "too_many_requests";
    case 503:
      return "service_unavailable";
    default:
      return "ERR_API";
  }
}

async function readError(response: Response): Promise<{ code: string; detail: string }> {
  let raw = "";
  try {
    raw = (await response.text()).trim();
  } catch {
    raw = "";
  }
  let code = defaultCode(response.status);
  let detail = raw;
  if (raw) {
    try {
      const parsed = JSON.parse(raw) as unknown;
      if (parsed !== null && typeof parsed === "object" && !Array.isArray(parsed)) {
        const body = parsed as { code?: unknown; message?: unknown };
        if (typeof body.code === "string" && body.code.length > 0) code = body.code;
        if (typeof body.message === "string" && body.message.length > 0) detail = body.message;
      }
    } catch {
      // Not JSON: keep the raw body as the detail.
    }
  }
  return { code, detail: detail || `HTTP ${response.status}` };
}

async function request<T>(
  method: string,
  path: string,
  body: unknown,
  options: ApiOptions,
): Promise<T> {
  await ensureClientConfigLoaded();
  const token = await readToken();
  if (!token) {
    throw new ApiError("未登录：未找到访问令牌", 0, "ERR_NO_TOKEN");
  }
  const headers: Record<string, string> = {
    Accept: "application/json",
    Authorization: `Bearer ${token}`,
  };
  const activeSpace = await Storage.getItem(ACTIVE_SPACE_STORAGE_KEY);
  if (activeSpace?.trim()) {
    headers["X-Lanting-Space"] = activeSpace.trim();
  }
  if (lockedChatUnlockToken) {
    headers[LOCKED_CHAT_HEADER] = lockedChatUnlockToken;
  }
  let payload: string | undefined;
  if (body !== undefined) {
    headers["Content-Type"] = "application/json";
    payload = JSON.stringify(body);
  }
  const base = (options.baseUrl ?? apiBaseUrl()).replace(/\/+$/, "");
  const response = await (options.fetchImpl ?? fetch)(`${base}${path}`, {
    method,
    headers,
    body: payload,
    signal: options.signal,
  });
  if (!response.ok) {
    const { code, detail } = await readError(response);
    throw new ApiError(
      `${method} ${path} 失败（HTTP ${response.status} ${code}）：${detail}`,
      response.status,
      code,
    );
  }
  if (response.status === 204) return undefined as T;
  const text = await response.text();
  if (!text) return undefined as T;
  return JSON.parse(text) as T;
}

async function requestText(path: string, options: ApiOptions = {}): Promise<string> {
  await ensureClientConfigLoaded();
  const token = await readToken();
  if (!token) {
    throw new ApiError("未登录：未找到访问令牌", 0, "ERR_NO_TOKEN");
  }
  const headers: Record<string, string> = {
    Accept: "text/plain, application/json",
    Authorization: `Bearer ${token}`,
  };
  const activeSpace = await Storage.getItem(ACTIVE_SPACE_STORAGE_KEY);
  if (activeSpace?.trim()) {
    headers["X-Lanting-Space"] = activeSpace.trim();
  }
  if (lockedChatUnlockToken) {
    headers[LOCKED_CHAT_HEADER] = lockedChatUnlockToken;
  }
  const base = (options.baseUrl ?? apiBaseUrl()).replace(/\/+$/, "");
  const response = await (options.fetchImpl ?? fetch)(`${base}${path}`, {
    method: "GET",
    headers,
    signal: options.signal,
  });
  if (!response.ok) {
    const { code, detail } = await readError(response);
    throw new ApiError(
      `GET ${path} 失败（HTTP ${response.status} ${code}）：${detail}`,
      response.status,
      code,
    );
  }
  return response.text();
}

async function publicRequest<T>(path: string, options: ApiOptions = {}): Promise<T> {
  await ensureClientConfigLoaded();
  const base = (options.baseUrl ?? apiBaseUrl()).replace(/\/+$/, "");
  const response = await (options.fetchImpl ?? fetch)(`${base}${path}`, {
    method: "GET",
    headers: { Accept: "application/json" },
    signal: options.signal,
  });
  if (!response.ok) {
    const { code, detail } = await readError(response);
    throw new ApiError(
      `GET ${path} 失败（HTTP ${response.status} ${code}）：${detail}`,
      response.status,
      code,
    );
  }
  return (await response.json()) as T;
}

async function publicPost<T>(
  path: string,
  body: unknown,
  options: ApiOptions = {},
): Promise<T> {
  await ensureClientConfigLoaded();
  const base = (options.baseUrl ?? apiBaseUrl()).replace(/\/+$/, "");
  const response = await (options.fetchImpl ?? fetch)(`${base}${path}`, {
    method: "POST",
    headers: {
      Accept: "application/json",
      "Content-Type": "application/json",
    },
    body: JSON.stringify(body),
    signal: options.signal,
  });
  if (!response.ok) {
    const { code, detail } = await readError(response);
    throw new ApiError(
      `POST ${path} 失败（HTTP ${response.status} ${code}）：${detail}`,
      response.status,
      code,
    );
  }
  return (await response.json()) as T;
}

/** Public client authentication configuration. */
export function getAuthConfig(options: ApiOptions = {}): Promise<AuthConfig> {
  return publicRequest<AuthConfig>("/auth/config", options);
}

export interface PasswordLoginResult {
  access_token: string;
  token_type: string;
  expires_in: number;
  user_id: string;
  email: string;
  display_name: string;
  tenant_id: string;
  must_change_password: boolean;
  setup_completed: boolean;
}

/** Self-hosted password login; the token is written by the caller. */
export function passwordLogin(
  email: string,
  password: string,
  options: ApiOptions = {},
): Promise<PasswordLoginResult> {
  return publicPost<PasswordLoginResult>(
    "/auth/password/login",
    { email, password },
    options,
  );
}

/** Change the initial local password. */
export function changePassword(
  currentPassword: string,
  newPassword: string,
  options: ApiOptions = {},
): Promise<{ must_change_password: boolean; setup_completed: boolean }> {
  return request(
    "POST",
    "/auth/password/change",
    { current_password: currentPassword, new_password: newPassword },
    options,
  );
}

export interface InitialSetupInput {
  workspace_name: string;
  description?: string;
  default_model?: string;
  allowed_models?: string[];
  workspace_instructions?: string;
}

/** Complete the first-login workspace initialization. */
export function completeInitialSetup(
  input: InitialSetupInput,
  options: ApiOptions = {},
): Promise<Me> {
  return request("POST", "/auth/setup", input, options);
}

/** Read the selected workspace space id. */
export async function readActiveSpace(): Promise<string | null> {
  return (await Storage.getItem(ACTIVE_SPACE_STORAGE_KEY))?.trim() || null;
}

/** Persist or clear the selected workspace space id. */
export async function writeActiveSpace(spaceId: string | null): Promise<void> {
  if (spaceId) {
    await Storage.setItem(ACTIVE_SPACE_STORAGE_KEY, spaceId);
  } else {
    await Storage.removeItem(ACTIVE_SPACE_STORAGE_KEY);
  }
}

/** Current identity and workspace memberships. */
export function getMe(options: ApiOptions = {}): Promise<Me> {
  return request<Me>("GET", "/me", undefined, options);
}

/** Update the current user's display name and preferences. */
export function updateMe(input: UpdateMeInput, options: ApiOptions = {}): Promise<Me> {
  return request<Me>("PATCH", "/me", definedFields(input), options);
}

/** Load the current user's public builder profile. */
export function getBuilderProfile(options: ApiOptions = {}): Promise<BuilderProfile> {
  return request<BuilderProfile>("GET", "/me/builder-profile", undefined, options);
}

/** Save the current user's public builder name and website. */
export function updateBuilderProfile(
  input: { display_name: string; website_url?: string | null },
  options: ApiOptions = {},
): Promise<BuilderProfile> {
  return request<BuilderProfile>(
    "PUT",
    "/me/builder-profile",
    definedFields(input),
    options,
  );
}

/** Verify the configured builder domain through its DNS TXT record. */
export function verifyBuilderProfile(
  options: ApiOptions = {},
): Promise<BuilderProfile> {
  return request<BuilderProfile>(
    "POST",
    "/me/builder-profile/verify",
    {},
    options,
  );
}

/** Load the current user's public profile and selectable published Sites. */
export function getMyPublicProfile(
  options: ApiOptions = {},
): Promise<MyPublicProfile> {
  return request<MyPublicProfile>("GET", "/me/public-profile", undefined, options);
}

/** Save the current user's public profile slug, biography and visibility. */
export function updateMyPublicProfile(
  input: { slug: string; bio: string; is_public: boolean },
  options: ApiOptions = {},
): Promise<MyPublicProfile> {
  return request<MyPublicProfile>(
    "PUT",
    "/me/public-profile",
    input,
    options,
  );
}

/** Add one owned published Site to the current user's public profile. */
export function addMyPublicProfileSite(
  siteId: string,
  options: ApiOptions = {},
): Promise<MyPublicProfile> {
  return request<MyPublicProfile>(
    "PUT",
    `/me/public-profile/sites/${encodeURIComponent(siteId)}`,
    {},
    options,
  );
}

/** Remove one Site from the current user's public profile. */
export function removeMyPublicProfileSite(
  siteId: string,
  options: ApiOptions = {},
): Promise<MyPublicProfile> {
  return request<MyPublicProfile>(
    "DELETE",
    `/me/public-profile/sites/${encodeURIComponent(siteId)}`,
    undefined,
    options,
  );
}

/** Export the current user's personal data without secrets. */
export function exportMyData(options: ApiOptions = {}): Promise<Record<string, unknown>> {
  return request<Record<string, unknown>>("GET", "/me/export", undefined, options);
}

/** Preview another agent's normalized setup without writing anything. */
export function previewWorkspaceImport(
  source: ImportSource,
  payload: Record<string, unknown>,
  options: ApiOptions = {},
): Promise<WorkspaceImportPreview> {
  return request<WorkspaceImportPreview>(
    "POST",
    "/imports/preview",
    { source, payload },
    options,
  );
}

/** Import another agent's setup without overwriting existing items. */
export function importWorkspace(
  source: ImportSource,
  payload: Record<string, unknown>,
  options: ApiOptions = {},
): Promise<WorkspaceImportResult> {
  return request<WorkspaceImportResult>(
    "POST",
    "/imports",
    { source, payload },
    options,
  );
}

/** Scan local agent sessions for manual selection. */
export function scanImportSessions(
  source: ImportSource,
  path?: string,
  options: ApiOptions = {},
): Promise<ImportScanSession[]> {
  return request<ImportScanSession[]>(
    "POST",
    "/imports/scan",
    definedFields({ source, path }),
    options,
  );
}

/** Import only the selected scanned sessions. */
export function importScannedSessions(
  source: ImportSource,
  keys: string[],
  options: ApiOptions = {},
): Promise<WorkspaceImportResult> {
  return request<WorkspaceImportResult>(
    "POST",
    "/imports/scan/import",
    { source, keys },
    options,
  );
}

/** Delete the current user's account. */
export function deleteMyAccount(options: ApiOptions = {}): Promise<void> {
  return request<void>("DELETE", "/me", undefined, options);
}

/** List spaces available to the current user. */
export function listSpaces(options: ApiOptions = {}): Promise<Membership[]> {
  return request<Membership[]>("GET", "/spaces", undefined, options);
}

export interface CreateSpaceInput {
  name: string;
  description?: string;
  parent_space_id?: string | null;
  inherit_from_parent?: boolean;
  default_model?: string | null;
  allowed_models?: string[];
  workspace_instructions?: string;
}

/** Create a space owned by the current user and initialize its basic info. */
export function createSpace(
  input: string | CreateSpaceInput,
  options: ApiOptions = {},
): Promise<Membership> {
  const body = typeof input === "string" ? { name: input } : input;
  return request<Membership>("POST", "/spaces", body, options);
}

/** Rename the selected space. */
export function updateSpace(id: string, name: string, options: ApiOptions = {}): Promise<Space> {
  return request<Space>(
    "PATCH",
    `/spaces/${encodeURIComponent(id)}`,
    { name },
    options,
  );
}

export interface UpdateSpaceInput {
  name: string;
  description?: string;
  parent_space_id?: string | null;
  inherit_from_parent?: boolean;
  default_model?: string | null;
  allowed_models?: string[];
  workspace_instructions?: string;
}

/** Update the selected space's basic info, hierarchy and team configuration. */
export function updateSpaceDetails(
  id: string,
  input: UpdateSpaceInput,
  options: ApiOptions = {},
): Promise<Space> {
  return request<Space>(
    "PATCH",
    `/spaces/${encodeURIComponent(id)}`,
    input,
    options,
  );
}

/** Effective team configuration for the active space. */
export function getTeamConfig(options: ApiOptions = {}): Promise<TeamConfig> {
  return request<TeamConfig>("GET", "/workspace/config", undefined, options);
}

export interface WorkspacePluginInput {
  plugin_id: string;
  name: string;
  version?: string;
  description?: string;
  manifest_url?: string | null;
  manifest?: Record<string, unknown>;
  enabled?: boolean;
}

/** List plugins owned by the active space. */
export function listPlugins(options: ApiOptions = {}): Promise<WorkspacePlugin[]> {
  return request<WorkspacePlugin[]>("GET", "/plugins", undefined, options);
}

/** Register a custom plugin in the active space. */
export function createPlugin(
  input: WorkspacePluginInput,
  options: ApiOptions = {},
): Promise<WorkspacePlugin> {
  return request<WorkspacePlugin>("POST", "/plugins", input, options);
}

/** Update a custom plugin in the active space. */
export function updatePlugin(
  id: string,
  input: Partial<WorkspacePluginInput>,
  options: ApiOptions = {},
): Promise<WorkspacePlugin> {
  return request<WorkspacePlugin>(
    "PATCH",
    `/plugins/${encodeURIComponent(id)}`,
    input,
    options,
  );
}

/** Delete a custom plugin from the active space. */
export function deletePlugin(id: string, options: ApiOptions = {}): Promise<void> {
  return request<void>(
    "DELETE",
    `/plugins/${encodeURIComponent(id)}`,
    undefined,
    options,
  );
}

/** Delete the selected space. */
export function deleteSpace(id: string, options: ApiOptions = {}): Promise<void> {
  return request<void>("DELETE", `/spaces/${encodeURIComponent(id)}`, undefined, options);
}

/** List members of the selected space. */
export function listMembers(options: ApiOptions = {}): Promise<Member[]> {
  return request<Member[]>("GET", "/members", undefined, options);
}

/** Change one member's role. */
export function updateMember(
  userId: string,
  role: Membership["role"],
  options: ApiOptions = {},
): Promise<Member> {
  return request<Member>(
    "PATCH",
    `/members/${encodeURIComponent(userId)}`,
    { role },
    options,
  );
}

/** Remove one member from the selected space. */
export function deleteMember(userId: string, options: ApiOptions = {}): Promise<void> {
  return request<void>(
    "DELETE",
    `/members/${encodeURIComponent(userId)}`,
    undefined,
    options,
  );
}

/** List invitations for the selected space. */
export function listInvitations(options: ApiOptions = {}): Promise<Invitation[]> {
  return request<Invitation[]>("GET", "/invitations", undefined, options);
}

/** Create a one-time invitation. */
export function createInvitation(
  email: string,
  role: Membership["role"],
  options: ApiOptions = {},
): Promise<CreatedInvitation> {
  return request<CreatedInvitation>("POST", "/invitations", { email, role }, options);
}

/** Revoke an invitation. */
export function revokeInvitation(id: string, options: ApiOptions = {}): Promise<void> {
  return request<void>(
    "DELETE",
    `/invitations/${encodeURIComponent(id)}`,
    undefined,
    options,
  );
}

/** Accept an invitation for the currently authenticated identity. */
export function acceptInvitation(token: string, options: ApiOptions = {}): Promise<Me> {
  return request<Me>(
    "POST",
    `/invitations/${encodeURIComponent(token)}/accept`,
    {},
    options,
  );
}

/** List the newest audit events of the selected space. */
export function listAuditEvents(limit = 100, options: ApiOptions = {}): Promise<AuditEvent[]> {
  return request<AuditEvent[]>(
    "GET",
    withQuery("/audit-events", [["limit", limit]]),
    undefined,
    options,
  );
}

export interface AuditExportOptions extends ApiOptions {
  format?: "json" | "csv";
  from?: string;
  to?: string;
  action?: string;
  limit?: number;
}

export interface ComplianceExportOptions extends ApiOptions {
  format?: "json" | "jsonl" | "csv";
  q?: string;
  from?: string;
  to?: string;
  user_id?: string;
  session_id?: string;
  limit?: number;
}

/** Export audit events as JSON or CSV text. */
export function exportAuditEvents(options: AuditExportOptions = {}): Promise<string> {
  return requestText(
    withQuery("/audit-events/export", [
      ["format", options.format ?? "json"],
      ["from", options.from],
      ["to", options.to],
      ["action", options.action],
      ["limit", options.limit ?? 1000],
    ]),
    options,
  );
}

/** Export matching workspace conversations for compliance or eDiscovery. */
export function exportComplianceData(
  options: ComplianceExportOptions = {},
): Promise<string> {
  return requestText(
    withQuery("/compliance/export", [
      ["format", options.format ?? "jsonl"],
      ["q", options.q],
      ["from", options.from],
      ["to", options.to],
      ["user_id", options.user_id],
      ["session_id", options.session_id],
      ["limit", options.limit ?? 100],
    ]),
    options,
  );
}

/** Drop keys whose value is `undefined`, keeping an explicit `null`. */
function definedFields<T extends object>(input: T): Record<string, unknown> {
  const out: Record<string, unknown> = {};
  for (const [key, value] of Object.entries(input)) {
    if (value !== undefined) out[key] = value;
  }
  return out;
}

function withQuery(
  path: string,
  params: Array<[string, string | number | boolean | null | undefined]>,
): string {
  const parts: string[] = [];
  for (const [key, value] of params) {
    if (value === undefined || value === null || value === "") continue;
    parts.push(`${encodeURIComponent(key)}=${encodeURIComponent(String(value))}`);
  }
  return parts.length > 0 ? `${path}?${parts.join("&")}` : path;
}

/** List the user's sessions (`GET /sessions`). */
export async function listSessions(options: ListSessionsOptions = {}): Promise<Session[]> {
  const path = withQuery("/sessions", [
    ["project_id", options.projectId ?? undefined],
    ["archived", options.archived ? true : undefined],
    ["limit", options.limit],
    ["offset", options.offset],
  ]);
  const data = await request<Session[] | { sessions?: Session[] }>(
    "GET",
    path,
    undefined,
    options,
  );
  if (Array.isArray(data)) return data;
  return data?.sessions ?? [];
}

/** List locked conversations after entering the account PIN. */
export function listLockedSessions(
  options: ListSessionsOptions = {},
): Promise<Session[]> {
  return request<Session[]>(
    "GET",
    withQuery("/sessions/locked", [
      ["limit", options.limit],
      ["offset", options.offset],
    ]),
    undefined,
    options,
  );
}

/** The root conversation and every hidden branch of it, root first. */
export function getSessionFamily(
  sessionId: string,
  options: ApiOptions = {},
): Promise<SessionFamilyMember[]> {
  return request<SessionFamilyMember[]>(
    "GET",
    `/sessions/${encodeURIComponent(sessionId)}/family`,
    undefined,
    options,
  );
}

/** Create a session (`POST /sessions`). */
export function createSession(
  title?: string,
  options: CreateSessionOptions = {},
): Promise<Session> {
  const body = definedFields({
    title: title && title.length > 0 ? title : undefined,
    project_id: options.projectId ?? undefined,
    temporary: options.temporary ? true : undefined,
    group_chat: options.groupChat ? true : undefined,
    participant_user_ids: options.participantUserIds?.length
      ? options.participantUserIds
      : undefined,
  });
  return request<Session>("POST", "/sessions", body, options);
}

/** Participants of a group conversation. */
export function listSessionParticipants(
  sessionId: string,
  options: ApiOptions = {},
): Promise<SessionParticipant[]> {
  return request<SessionParticipant[]>(
    "GET",
    `/sessions/${encodeURIComponent(sessionId)}/participants`,
    undefined,
    options,
  );
}

/** Adds space members to a group conversation. */
export function addSessionParticipants(
  sessionId: string,
  userIds: string[],
  options: ApiOptions = {},
): Promise<SessionParticipant[]> {
  return request<SessionParticipant[]>(
    "POST",
    `/sessions/${encodeURIComponent(sessionId)}/participants`,
    { user_ids: userIds },
    options,
  );
}

/** Removes one participant from a group conversation. */
export function removeSessionParticipant(
  sessionId: string,
  userId: string,
  options: ApiOptions = {},
): Promise<void> {
  return request<void>(
    "DELETE",
    `/sessions/${encodeURIComponent(sessionId)}/participants/${encodeURIComponent(userId)}`,
    undefined,
    options,
  );
}

/** Message author attribution for one session. */
export function listMessageAuthors(
  sessionId: string,
  options: ApiOptions = {},
): Promise<MessageAuthor[]> {
  return request<MessageAuthor[]>(
    "GET",
    `/sessions/${encodeURIComponent(sessionId)}/message-authors`,
    undefined,
    options,
  );
}

/** Latest read positions for the participants of a group conversation. */
export function listSessionReads(
  sessionId: string,
  options: ApiOptions = {},
): Promise<SessionReadCursor[]> {
  return request<SessionReadCursor[]>(
    "GET",
    `/sessions/${encodeURIComponent(sessionId)}/reads`,
    undefined,
    options,
  );
}

/** Advance the current user's read position in a group conversation. */
export function markSessionRead(
  sessionId: string,
  messageId: string,
  options: ApiOptions = {},
): Promise<SessionReadCursor> {
  return request<SessionReadCursor>(
    "POST",
    `/sessions/${encodeURIComponent(sessionId)}/reads`,
    { message_id: messageId },
    options,
  );
}

/** List Pulse digests of the authenticated user. */
export function listPulse(limit = 10, options: ApiOptions = {}): Promise<PulseDigest[]> {
  return request<PulseDigest[]>("GET", `/pulse?limit=${encodeURIComponent(String(limit))}`, undefined, options);
}

/** Generate and store a new Pulse digest. */
export function generatePulse(options: ApiOptions = {}): Promise<PulseDigest> {
  return request<PulseDigest>("POST", "/pulse/generate", undefined, options);
}

/** Mark one Pulse digest read. */
export function markPulseRead(id: string, options: ApiOptions = {}): Promise<PulseDigest> {
  return request<PulseDigest>(
    "POST",
    `/pulse/${encodeURIComponent(id)}/read`,
    undefined,
    options,
  );
}

/** List in-app notifications of the authenticated user. */
export function listNotifications(
  limit = 50,
  options: ApiOptions = {},
): Promise<NotificationItem[]> {
  return request<NotificationItem[]>(
    "GET",
    `/notifications?limit=${encodeURIComponent(String(limit))}`,
    undefined,
    options,
  );
}

/** Mark one notification read. */
export function markNotificationRead(
  id: string,
  options: ApiOptions = {},
): Promise<NotificationItem> {
  return request<NotificationItem>(
    "POST",
    `/notifications/${encodeURIComponent(id)}/read`,
    undefined,
    options,
  );
}

/** Mark every unread notification read. */
export function markAllNotificationsRead(
  options: ApiOptions = {},
): Promise<{ updated: number }> {
  return request<{ updated: number }>(
    "POST",
    "/notifications/read-all",
    undefined,
    options,
  );
}

/** Background activity of the authenticated user in the active space. */
export function getActivity(limit = 20, options: ApiOptions = {}): Promise<Activity> {
  return request<Activity>(
    "GET",
    `/activity?limit=${encodeURIComponent(String(limit))}`,
    undefined,
    options,
  );
}

/** Patch a session (`PATCH /sessions/{id}`). */
export function updateSession(
  sessionId: string,
  patch: UpdateSessionInput,
  options: ApiOptions = {},
): Promise<Session> {
  const body = definedFields({
    title: patch.title,
    pinned: patch.pinned,
    archived: patch.archived,
    project_id: patch.project_id,
  });
  return request<Session>(
    "PATCH",
    `/sessions/${encodeURIComponent(sessionId)}`,
    body,
    options,
  );
}

/** Whether the account has configured a locked-chat PIN. */
export function getLockedChatPin(
  options: ApiOptions = {},
): Promise<LockedChatPinStatus> {
  return request<LockedChatPinStatus>("GET", "/me/locked-chat-pin", undefined, options);
}

/** Configure or rotate the locked-chat PIN. */
export async function setLockedChatPin(
  input: { pin: string; current_pin?: string },
  options: ApiOptions = {},
): Promise<LockedChatPinStatus> {
  const status = await request<LockedChatPinStatus>(
    "PUT",
    "/me/locked-chat-pin",
    definedFields(input),
    options,
  );
  lockedChatUnlockToken = null;
  return status;
}

/** Remove the locked-chat PIN and restore all locked conversations. */
export async function removeLockedChatPin(
  pin: string,
  options: ApiOptions = {},
): Promise<LockedChatPinStatus> {
  const status = await request<LockedChatPinStatus>(
    "DELETE",
    "/me/locked-chat-pin",
    { pin },
    options,
  );
  lockedChatUnlockToken = null;
  return status;
}

/** Verify the PIN and receive a short-lived in-memory unlock grant. */
export async function unlockLockedChat(
  pin: string,
  options: ApiOptions = {},
): Promise<LockedChatUnlockGrant> {
  const grant = await request<LockedChatUnlockGrant>(
    "POST",
    "/me/locked-chat/unlock",
    { pin },
    options,
  );
  lockedChatUnlockToken = grant.token;
  return grant;
}

/** Lock a conversation family behind the account PIN. */
export function lockSession(sessionId: string, options: ApiOptions = {}): Promise<Session> {
  return request<Session>(
    "POST",
    `/sessions/${encodeURIComponent(sessionId)}/lock`,
    {},
    options,
  );
}

/** Unlock a conversation family with the current in-memory grant. */
export function unlockSession(sessionId: string, options: ApiOptions = {}): Promise<Session> {
  return request<Session>(
    "POST",
    `/sessions/${encodeURIComponent(sessionId)}/unlock`,
    {},
    options,
  );
}

/** Load the caller's private composer draft for a session. */
export function getSessionDraft(
  sessionId: string,
  options: ApiOptions = {},
): Promise<SessionDraft> {
  return request<SessionDraft>(
    "GET",
    `/sessions/${encodeURIComponent(sessionId)}/draft`,
    undefined,
    options,
  );
}

/** Save or clear the caller's private composer draft for a session. */
export function saveSessionDraft(
  sessionId: string,
  text: string,
  options: ApiOptions = {},
): Promise<SessionDraft> {
  return request<SessionDraft>(
    "PUT",
    `/sessions/${encodeURIComponent(sessionId)}/draft`,
    { text },
    options,
  );
}

/** Delete a session (`DELETE /sessions/{id}`). */
export function deleteSession(sessionId: string, options: ApiOptions = {}): Promise<void> {
  return request<void>(
    "DELETE",
    `/sessions/${encodeURIComponent(sessionId)}`,
    undefined,
    options,
  );
}

export type SessionBulkAction =
  | "archive"
  | "unarchive"
  | "pin"
  | "unpin"
  | "delete"
  | "move";

export interface BulkSessionRequest {
  sessionIds?: string[];
  all?: boolean;
  projectId?: string;
  targetProjectId?: string | null;
  confirm?: string;
}

export interface BulkSessionResult {
  action: SessionBulkAction;
  affected: number;
}

/** Apply one atomic bulk action to selected or all caller-owned sessions. */
export function bulkSessions(
  action: SessionBulkAction,
  input: BulkSessionRequest = {},
  options: ApiOptions = {},
): Promise<BulkSessionResult> {
  return request<BulkSessionResult>(
    "POST",
    "/sessions/bulk",
    {
      action,
      ...(input.sessionIds !== undefined
        ? { session_ids: input.sessionIds }
        : {}),
      ...(input.all !== undefined ? { all: input.all } : {}),
      ...(input.projectId !== undefined
        ? { project_id: input.projectId }
        : {}),
      ...(input.targetProjectId !== undefined
        ? { target_project_id: input.targetProjectId }
        : {}),
      ...(input.confirm !== undefined ? { confirm: input.confirm } : {}),
    },
    options,
  );
}

/** Restore the recent transcript of a session (`GET /sessions/{id}/messages`). */
export function listMessages(
  sessionId: string,
  limit = 200,
  options: ListMessagesOptions = {},
): Promise<Message[]> {
  return request<Message[]>(
    "GET",
    withQuery(`/sessions/${encodeURIComponent(sessionId)}/messages`, [
      ["limit", limit],
      ["before", options.before],
    ]),
    undefined,
    options,
  );
}

/** List user-authored turns and the exact session-wide turn count. */
export function listSessionTurns(
  sessionId: string,
  options: { limit?: number; before?: string } = {},
  apiOptions: ApiOptions = {},
): Promise<SessionTurnPage> {
  return request<SessionTurnPage>(
    "GET",
    withQuery(`/sessions/${encodeURIComponent(sessionId)}/turns`, [
      ["limit", options.limit ?? 100],
      ["before", options.before],
    ]),
    undefined,
    apiOptions,
  );
}

/** Predict the user's likely next message for the latest assistant turn. */
export function predictSessionMessage(
  sessionId: string,
  input: { model?: string | null } = {},
  options: ApiOptions = {},
): Promise<ComposerPrediction> {
  return request<ComposerPrediction>(
    "POST",
    `/sessions/${encodeURIComponent(sessionId)}/prediction`,
    definedFields({ model: input.model ?? undefined }),
    options,
  );
}

/** Download a session transcript as Markdown or JSON text. */
export function exportSession(
  sessionId: string,
  format: "markdown" | "json" = "markdown",
  options: ApiOptions = {},
): Promise<string> {
  return requestText(
    withQuery(`/sessions/${encodeURIComponent(sessionId)}/export`, [["format", format]]),
    options,
  );
}

/** Search session titles (`GET /sessions/search?q=&project_id=`). */
export async function searchSessions(
  query: string,
  options: SearchSessionsOptions = {},
): Promise<Session[]> {
  const path = withQuery("/sessions/search", [
    ["q", query],
    ["project_id", options.projectId ?? undefined],
    ["limit", options.limit],
    ["offset", options.offset],
  ]);
  const data = await request<Session[] | { sessions?: Session[] }>(
    "GET",
    path,
    undefined,
    options,
  );
  if (Array.isArray(data)) return data;
  return data?.sessions ?? [];
}

/** Search sessions, projects, pages, files, and knowledge in the active space. */
export function searchWorkspace(
  query: string,
  limit = 8,
  options: ApiOptions = {},
): Promise<WorkspaceSearch> {
  return request<WorkspaceSearch>(
    "GET",
    withQuery("/search", [
      ["q", query],
      ["limit", limit],
    ]),
    undefined,
    options,
  );
}

/** List the user's projects (`GET /projects`). */
export async function listProjects(options: ApiOptions = {}): Promise<Project[]> {
  const data = await request<Project[] | { projects?: Project[] }>(
    "GET",
    "/projects",
    undefined,
    options,
  );
  if (Array.isArray(data)) return data;
  return data?.projects ?? [];
}

/** Create a project (`POST /projects`). */
export function createProject(
  input: CreateProjectInput,
  options: ApiOptions = {},
): Promise<Project> {
  const body = definedFields({
    name: input.name,
    instructions: input.instructions,
    default_model: input.default_model,
    repository_url: input.repository_url,
    visibility: input.visibility,
  });
  return request<Project>("POST", "/projects", body, options);
}

/** Patch a project (`PATCH /projects/{id}`). */
export function updateProject(
  projectId: string,
  patch: UpdateProjectInput,
  options: ApiOptions = {},
): Promise<Project> {
  const body = definedFields({
    name: patch.name,
    instructions: patch.instructions,
    default_model: patch.default_model,
    repository_url: patch.repository_url,
    visibility: patch.visibility,
  });
  return request<Project>(
    "PATCH",
    `/projects/${encodeURIComponent(projectId)}`,
    body,
    options,
  );
}

/** Delete a project (`DELETE /projects/{id}`). */
export function deleteProject(projectId: string, options: ApiOptions = {}): Promise<void> {
  return request<void>(
    "DELETE",
    `/projects/${encodeURIComponent(projectId)}`,
    undefined,
    options,
  );
}

/** List the owner and collaborators of a Project. */
export function listProjectMembers(
  projectId: string,
  options: ApiOptions = {},
): Promise<ProjectMember[]> {
  return request<ProjectMember[]>(
    "GET",
    `/projects/${encodeURIComponent(projectId)}/members`,
    undefined,
    options,
  );
}

/** Add or update one Project collaborator. */
export function setProjectMember(
  projectId: string,
  userId: string,
  role: "editor" | "viewer",
  options: ApiOptions = {},
): Promise<ProjectMember> {
  return request<ProjectMember>(
    "PUT",
    `/projects/${encodeURIComponent(projectId)}/members/${encodeURIComponent(userId)}`,
    { role },
    options,
  );
}

/** Remove one explicit Project collaborator. */
export function removeProjectMember(
  projectId: string,
  userId: string,
  options: ApiOptions = {},
): Promise<void> {
  return request<void>(
    "DELETE",
    `/projects/${encodeURIComponent(projectId)}/members/${encodeURIComponent(userId)}`,
    undefined,
    options,
  );
}

/** Create a revocable public template link for a Project. */
export function createProjectShare(
  projectId: string,
  expiresInHours?: number,
  options: ApiOptions = {},
): Promise<CreatedProjectShare> {
  return request<CreatedProjectShare>(
    "POST",
    `/projects/${encodeURIComponent(projectId)}/shares`,
    definedFields({ expires_in_hours: expiresInHours }),
    options,
  );
}

/** List share links for one Project. */
export function listProjectShares(
  projectId: string,
  options: ApiOptions = {},
): Promise<ProjectShare[]> {
  return request<ProjectShare[]>(
    "GET",
    `/projects/${encodeURIComponent(projectId)}/shares`,
    undefined,
    options,
  );
}

/** Revoke a Project share link. */
export function revokeProjectShare(
  shareId: string,
  options: ApiOptions = {},
): Promise<ProjectShare> {
  return request<ProjectShare>(
    "DELETE",
    `/project-shares/${encodeURIComponent(shareId)}`,
    undefined,
    options,
  );
}

/** Resolve a public Project snapshot without authentication. */
export function getPublicProjectShare(
  token: string,
  options: ApiOptions = {},
): Promise<PublicProjectShare> {
  return request<PublicProjectShare>(
    "GET",
    `/project-shares/${encodeURIComponent(token)}/json`,
    undefined,
    options,
  );
}

/** Import a shared Project template into the current space. */
export function importProjectShare(
  token: string,
  options: ApiOptions = {},
): Promise<Project> {
  return request<Project>(
    "POST",
    `/project-shares/${encodeURIComponent(token)}/import`,
    {},
    options,
  );
}

export interface ModelListOptions extends ApiOptions {
  /** Include models outside the current space allowlist. */
  all?: boolean;
}

/** List the model catalogue (`GET /models`). */
export async function listModels(options: ModelListOptions = {}): Promise<ModelInfo[]> {
  const path = withQuery("/models", [["all", options.all ? true : undefined]]);
  const data = await request<ModelInfo[] | { models?: ModelInfo[] }>(
    "GET",
    path,
    undefined,
    options,
  );
  if (Array.isArray(data)) return data;
  return data?.models ?? [];
}

/** List provider adapters accepted by platform model credentials (`GET /providers`). */
export async function listModelProviders(
  options: ApiOptions = {},
): Promise<ModelProviderOption[]> {
  const data = await request<ModelProviderOption[] | { providers?: ModelProviderOption[] }>(
    "GET",
    "/providers",
    undefined,
    options,
  );
  return Array.isArray(data) ? data : (data?.providers ?? []);
}

/** List team and personal model configurations (`GET /model-configs`). */
export async function listModelConfigs(
  scope?: ModelConfigScope,
  options: ApiOptions = {},
): Promise<ModelConfig[]> {
  const path = withQuery("/model-configs", [["scope", scope]]);
  const data = await request<ModelConfig[] | { configs?: ModelConfig[] }>(
    "GET",
    path,
    undefined,
    options,
  );
  return Array.isArray(data) ? data : (data?.configs ?? []);
}

/** Create a model configuration (`POST /model-configs`). */
export function createModelConfig(
  input: ModelConfigInput,
  options: ApiOptions = {},
): Promise<ModelConfig> {
  return request<ModelConfig>(
    "POST",
    "/model-configs",
    definedFields({
      scope: input.scope,
      name: input.name,
      provider: input.provider,
      base_url: input.base_url,
      token: input.token,
      models: input.models,
    }),
    options,
  );
}

/** List every model service visible to the caller (`GET /model-services`). */
export async function listModelServices(
  options: ApiOptions = {},
): Promise<ModelService[]> {
  return request<ModelService[]>("GET", "/model-services", undefined, options);
}

/** Create one platform, team or personal model service. */
export function createModelService(
  input: ModelServiceInput,
  options: ApiOptions = {},
): Promise<ModelService> {
  return request<ModelService>("POST", "/model-services", input, options);
}

/** Revoke one model service without revealing its stored credential. */
export function deleteModelService(
  id: string,
  options: ApiOptions = {},
): Promise<void> {
  return request<void>("DELETE", `/model-services/${id}`, undefined, options);
}

export function getPlatformStatus(
  options: ApiOptions = {},
): Promise<{ is_platform_admin: boolean }> {
  return request("GET", "/platform/me", undefined, options);
}

export async function listSkillFiles(
  skillId: string,
  options: ApiOptions = {},
): Promise<SkillFile[]> {
  return request<SkillFile[]>("GET", `/skills/${skillId}/files`, undefined, options);
}

export function getSkillFile(
  skillId: string,
  path: string,
  options: ApiOptions = {},
): Promise<SkillFileContent> {
  return request<SkillFileContent>(
    "GET",
    withQuery(`/skills/${skillId}/files/content`, [["path", path]]),
    undefined,
    options,
  );
}

export async function listFeishuBots(
  options: ApiOptions = {},
): Promise<FeishuBot[]> {
  return request<FeishuBot[]>("GET", "/feishu-bots", undefined, options);
}

export function createFeishuBot(
  input: {
    name: string;
    app_id: string;
    app_secret: string;
    agent_id?: string | null;
    allowed_modes: Array<"request" | "approve_for_me">;
  },
  options: ApiOptions = {},
): Promise<FeishuBot> {
  return request<FeishuBot>("POST", "/feishu-bots", input, options);
}

export function deleteFeishuBot(
  id: string,
  options: ApiOptions = {},
): Promise<void> {
  return request<void>("DELETE", `/feishu-bots/${id}`, undefined, options);
}

export function bindFeishuIdentity(
  id: string,
  externalUserId: string,
  options: ApiOptions = {},
): Promise<void> {
  return request<void>(
    "POST",
    `/feishu-bots/${id}/bind`,
    { external_user_id: externalUserId },
    options,
  );
}

export function startFeishuOAuth(
  id: string,
  options: ApiOptions = {},
): Promise<{ authorization_url: string; expires_in: number }> {
  return request(
    "POST",
    `/feishu-bots/${id}/oauth/start`,
    {},
    options,
  );
}

export async function listPlatformSpaces(
  options: ApiOptions = {},
): Promise<PlatformSpace[]> {
  return request<PlatformSpace[]>("GET", "/platform/spaces", undefined, options);
}

export function createPlatformSpace(
  input: { tenant_id: string; name: string; administrator_user_id: string },
  options: ApiOptions = {},
): Promise<PlatformSpace> {
  return request<PlatformSpace>("POST", "/platform/spaces", input, options);
}

export function listPlatformMembers(
  tenantId: string,
  spaceId: string,
  options: ApiOptions = {},
): Promise<PlatformMember[]> {
  return request<PlatformMember[]>(
    "GET",
    `/platform/spaces/${tenantId}/${spaceId}/members`,
    undefined,
    options,
  );
}

export function setPlatformMemberRole(
  tenantId: string,
  spaceId: string,
  userId: string,
  role: PlatformMember["role"],
  options: ApiOptions = {},
): Promise<PlatformMember> {
  return request<PlatformMember>(
    "PUT",
    `/platform/spaces/${tenantId}/${spaceId}/members`,
    { user_id: userId, role },
    options,
  );
}

export function removePlatformMember(
  tenantId: string,
  spaceId: string,
  userId: string,
  options: ApiOptions = {},
): Promise<void> {
  return request<void>(
    "DELETE",
    `/platform/spaces/${tenantId}/${spaceId}/members/${userId}`,
    undefined,
    options,
  );
}

/** Update a model configuration (`PATCH /model-configs/{id}`). */
export function updateModelConfig(
  configId: string,
  input: ModelConfigInput,
  options: ApiOptions = {},
): Promise<ModelConfig> {
  return request<ModelConfig>(
    "PATCH",
    `/model-configs/${encodeURIComponent(configId)}`,
    definedFields({
      name: input.name,
      provider: input.provider,
      base_url: input.base_url,
      token: input.token,
      models: input.models,
    }),
    options,
  );
}

/** Revoke a model configuration (`DELETE /model-configs/{id}`). */
export function deleteModelConfig(
  configId: string,
  options: ApiOptions = {},
): Promise<void> {
  return request<void>(
    "DELETE",
    `/model-configs/${encodeURIComponent(configId)}`,
    undefined,
    options,
  );
}

/** Fetch models from an OpenAI-compatible endpoint (`POST /model-configs/fetch-models`). */
export function fetchModelConfigModels(
  input: FetchModelsInput,
  options: ApiOptions = {},
): Promise<ModelConfigModel[]> {
  return request<ModelConfigModel[]>(
    "POST",
    "/model-configs/fetch-models",
    definedFields({
      base_url: input.base_url,
      token: input.token,
      config_id: input.config_id,
    }),
    options,
  );
}

/** Read the token usage summary (`GET /usage?from=&to=`). */
export function getUsage(options: UsageOptions = {}): Promise<UsageSummary> {
  const path = withQuery("/usage", [
    ["from", options.from],
    ["to", options.to],
  ]);
  return request<UsageSummary>("GET", path, undefined, options);
}

/** Usage split by model, day and member. */
export function getUsageBreakdown(
  options: UsageOptions = {},
): Promise<UsageBreakdown> {
  const path = withQuery("/usage/breakdown", [
    ["from", options.from],
    ["to", options.to],
  ]);
  return request<UsageBreakdown>("GET", path, undefined, options);
}

/** Store a BYOK credential (`POST /credentials`). */
export function createCredential(
  input: CreateCredentialInput,
  options: ApiOptions = {},
): Promise<Credential> {
  const body = definedFields({
    provider: input.provider,
    base_url: input.base_url,
    label: input.label,
    api_key: input.api_key,
  });
  return request<Credential>("POST", "/credentials", body, options);
}

/** Update a platform provider credential without requiring token rotation. */
export function updateCredential(
  credentialId: string,
  input: { base_url?: string; label?: string; api_key?: string },
  options: ApiOptions = {},
): Promise<Credential> {
  return request<Credential>(
    "PATCH",
    `/credentials/${encodeURIComponent(credentialId)}`,
    definedFields(input),
    options,
  );
}

/** List the user's credentials, redacted (`GET /credentials`). */
export async function listCredentials(options: ApiOptions = {}): Promise<Credential[]> {
  const data = await request<Credential[] | { credentials?: Credential[] }>(
    "GET",
    "/credentials",
    undefined,
    options,
  );
  if (Array.isArray(data)) return data;
  return data?.credentials ?? [];
}

/** Revoke a credential (`DELETE /credentials/{id}`). */
export function deleteCredential(credentialId: string, options: ApiOptions = {}): Promise<void> {
  return request<void>(
    "DELETE",
    `/credentials/${encodeURIComponent(credentialId)}`,
    undefined,
    options,
  );
}

/** List personal access token metadata (`GET /api-keys`). */
export function listApiKeys(options: ApiOptions = {}): Promise<Pat[]> {
  return request<Pat[]>("GET", "/api-keys", undefined, options);
}

/** Create a personal access token; plaintext is returned once. */
export function createApiKey(
  name: string,
  scopes: string[] = [],
  options: ApiOptions = {},
): Promise<Pat> {
  return request<Pat>("POST", "/api-keys", { name, scopes }, options);
}

/** Revoke a personal access token (`DELETE /api-keys/{id}`). */
export function deleteApiKey(id: string, options: ApiOptions = {}): Promise<void> {
  return request<void>(
    "DELETE",
    `/api-keys/${encodeURIComponent(id)}`,
    undefined,
    options,
  );
}

/** List service accounts in the current space. */
export function listServiceAccounts(options: ApiOptions = {}): Promise<ServiceAccount[]> {
  return request<ServiceAccount[]>("GET", "/service-accounts", undefined, options);
}

/** Create one service account. */
export function createServiceAccount(
  name: string,
  role: ServiceAccountRole,
  options: ApiOptions = {},
): Promise<ServiceAccount> {
  return request<ServiceAccount>("POST", "/service-accounts", { name, role }, options);
}

/** Enable or disable one service account. */
export function setServiceAccountEnabled(
  id: string,
  enabled: boolean,
  options: ApiOptions = {},
): Promise<ServiceAccount> {
  return request<ServiceAccount>(
    "PATCH",
    `/service-accounts/${encodeURIComponent(id)}`,
    { enabled },
    options,
  );
}

/** Delete one service account and revoke its tokens. */
export function deleteServiceAccount(id: string, options: ApiOptions = {}): Promise<void> {
  return request<void>(
    "DELETE",
    `/service-accounts/${encodeURIComponent(id)}`,
    undefined,
    options,
  );
}

/** List token metadata for one service account. */
export function listServiceAccountTokens(
  id: string,
  options: ApiOptions = {},
): Promise<ServiceAccountToken[]> {
  return request<ServiceAccountToken[]>(
    "GET",
    `/service-accounts/${encodeURIComponent(id)}/tokens`,
    undefined,
    options,
  );
}

/** Create one expiring service-account token; plaintext is returned once. */
export function createServiceAccountToken(
  id: string,
  name: string,
  scopes: string[],
  ttl: number,
  options: ApiOptions = {},
): Promise<ServiceAccountToken> {
  return request<ServiceAccountToken>(
    "POST",
    `/service-accounts/${encodeURIComponent(id)}/tokens`,
    { name, scopes, ttl },
    options,
  );
}

/** Permanently revoke one service-account token. */
export function revokeServiceAccountToken(
  accountId: string,
  tokenId: string,
  options: ApiOptions = {},
): Promise<ServiceAccountToken> {
  return request<ServiceAccountToken>(
    "DELETE",
    `/service-accounts/${encodeURIComponent(accountId)}/tokens/${encodeURIComponent(tokenId)}`,
    undefined,
    options,
  );
}

/** Start a run in a session (`POST /sessions/{sessionId}/runs`). */
export function createRun(
  sessionId: string,
  text: string,
  options: CreateRunOptions = {},
): Promise<Run> {
  const body = runOptionsBody(text, options);
  return request<Run>(
    "POST",
    `/sessions/${encodeURIComponent(sessionId)}/runs`,
    body,
    options,
  );
}

/** List editable and confirmed plans for one conversation. */
export function listPlans(
  sessionId: string,
  options: ApiOptions = {},
): Promise<Plan[]> {
  return request<Plan[]>(
    "GET",
    `/sessions/${encodeURIComponent(sessionId)}/plans`,
    undefined,
    options,
  );
}

/** Replace an editable plan draft. */
export function updatePlan(
  planId: string,
  input: PlanInput,
  options: ApiOptions = {},
): Promise<Plan> {
  return request<Plan>(
    "PATCH",
    `/plans/${encodeURIComponent(planId)}`,
    input,
    options,
  );
}

/** Confirm a plan snapshot, create its goal, and start step one. */
export function confirmPlan(
  planId: string,
  options: GoalRunOptions = {},
): Promise<{ plan: Plan; goal: Goal }> {
  return request<{ plan: Plan; goal: Goal }>(
    "POST",
    `/plans/${encodeURIComponent(planId)}/confirm`,
    goalRunOptionsBody(options),
    options,
  );
}

/** List proposed, active, and archived goals for one conversation. */
export function listGoals(
  sessionId: string,
  options: ApiOptions = {},
): Promise<Goal[]> {
  return request<Goal[]>(
    "GET",
    `/sessions/${encodeURIComponent(sessionId)}/goals`,
    undefined,
    options,
  );
}

/** Edit a goal proposal or its pending steps while paused. */
export function updateGoal(
  goalId: string,
  input: GoalInput,
  options: ApiOptions = {},
): Promise<Goal> {
  return request<Goal>(
    "PATCH",
    `/goals/${encodeURIComponent(goalId)}`,
    input,
    options,
  );
}

/** Confirm a proposed goal and start its first step. */
export function startGoal(
  goalId: string,
  options: GoalRunOptions = {},
): Promise<Goal> {
  return request<Goal>(
    "POST",
    `/goals/${encodeURIComponent(goalId)}/start`,
    goalRunOptionsBody(options),
    options,
  );
}

/** Resume a paused or waiting goal. */
export function resumeGoal(
  goalId: string,
  options: GoalRunOptions = {},
): Promise<Goal> {
  return request<Goal>(
    "POST",
    `/goals/${encodeURIComponent(goalId)}/resume`,
    goalRunOptionsBody(options),
    options,
  );
}

export function pauseGoal(goalId: string, options: ApiOptions = {}): Promise<Goal> {
  return request<Goal>("POST", `/goals/${encodeURIComponent(goalId)}/pause`, {}, options);
}

export function cancelGoal(goalId: string, options: ApiOptions = {}): Promise<Goal> {
  return request<Goal>("POST", `/goals/${encodeURIComponent(goalId)}/cancel`, {}, options);
}

export function completeGoal(goalId: string, options: ApiOptions = {}): Promise<Goal> {
  return request<Goal>("POST", `/goals/${encodeURIComponent(goalId)}/complete`, {}, options);
}

/** Send a group-chat message; only an explicit `@ChatGPT` mention starts a run. */
export function sendSessionMessage(
  sessionId: string,
  text: string,
  options: CreateRunOptions = {},
): Promise<GroupMessageResponse> {
  const body = runOptionsBody(text, options);
  return request<GroupMessageResponse>(
    "POST",
    `/sessions/${encodeURIComponent(sessionId)}/messages`,
    body,
    options,
  );
}

/** Fork a session before a message and start a replacement run. */
export function createBranch(
  sessionId: string,
  beforeMessageId: string | null,
  text: string,
  options: CreateRunOptions = {},
): Promise<SessionBranch> {
  const body = definedFields({
    ...runOptionsBody(text, options),
    before_message_id: beforeMessageId ?? undefined,
  });
  return request<SessionBranch>(
    "POST",
    `/sessions/${encodeURIComponent(sessionId)}/branches`,
    body,
    options,
  );
}

function runOptionsBody(
  text: string,
  options: CreateRunOptions,
): Record<string, unknown> {
  const knowledgeCollectionIds = Array.from(
    new Set(
      (options.knowledgeCollectionIds ?? [])
        .map((id) => id.trim())
        .filter(Boolean),
    ),
  );
  return definedFields({
    input: { type: "text", text },
    model: options.model ?? undefined,
    attachments: options.attachments?.length ? options.attachments : undefined,
    agent_id: options.agentId ?? undefined,
    reasoning_effort: options.reasoningEffort ?? undefined,
    permission_mode:
      options.permissionMode && options.permissionMode !== "request"
        ? options.permissionMode
        : undefined,
    mode: options.mode ?? undefined,
    goal_id: options.goalId ?? undefined,
    mcp_accounts: options.mcpAccounts?.length ? options.mcpAccounts : undefined,
    knowledge_collection_ids:
      knowledgeCollectionIds.length > 0 ? knowledgeCollectionIds : undefined,
    max_steps: options.maxSteps ?? undefined,
    workspace_root: options.workspaceRoot ?? undefined,
  });
}

function goalRunOptionsBody(options: GoalRunOptions): Record<string, unknown> {
  const knowledgeCollectionIds = Array.from(
    new Set(
      (options.knowledgeCollectionIds ?? [])
        .map((id) => id.trim())
        .filter(Boolean),
    ),
  );
  return definedFields({
    model: options.model ?? undefined,
    agent_id: options.agentId ?? undefined,
    reasoning_effort: options.reasoningEffort ?? undefined,
    permission_mode:
      options.permissionMode && options.permissionMode !== "request"
        ? options.permissionMode
        : undefined,
    mcp_accounts: options.mcpAccounts?.length ? options.mcpAccounts : undefined,
    knowledge_collection_ids:
      knowledgeCollectionIds.length > 0 ? knowledgeCollectionIds : undefined,
    max_steps: options.maxSteps ?? undefined,
    workspace_root: options.workspaceRoot ?? undefined,
  });
}

/** List scheduled tasks in the active space. */
export async function listTasks(options: ApiOptions = {}): Promise<ScheduledTask[]> {
  const data = await request<ScheduledTask[] | { tasks?: ScheduledTask[] }>(
    "GET",
    "/tasks",
    undefined,
    options,
  );
  return Array.isArray(data) ? data : (data?.tasks ?? []);
}

/** Create a recurring prompt. */
export function createTask(
  input: CreateScheduledTaskInput,
  options: ApiOptions = {},
): Promise<ScheduledTask> {
  const body = definedFields({
    name: input.name,
    prompt: input.prompt,
    schedule_kind: input.schedule_kind,
    interval_minutes: input.interval_minutes,
    timezone: input.timezone,
    run_time: input.run_time,
    weekdays: input.weekdays,
    day_of_month: input.day_of_month,
    run_at: input.run_at,
    model: input.model ?? undefined,
    project_id: input.project_id ?? undefined,
    session_id: input.session_id ?? undefined,
    enabled: input.enabled,
  });
  return request<ScheduledTask>("POST", "/tasks", body, options);
}

/** Update, pause, or resume a scheduled task. */
export function updateTask(
  taskId: string,
  patch: UpdateScheduledTaskInput,
  options: ApiOptions = {},
): Promise<ScheduledTask> {
  const body = definedFields({
    name: patch.name,
    prompt: patch.prompt,
    schedule_kind: patch.schedule_kind,
    interval_minutes: patch.interval_minutes,
    timezone: patch.timezone,
    run_time: patch.run_time,
    weekdays: patch.weekdays,
    day_of_month: patch.day_of_month,
    run_at: patch.run_at,
    model: patch.model,
    enabled: patch.enabled,
  });
  return request<ScheduledTask>(
    "PATCH",
    `/tasks/${encodeURIComponent(taskId)}`,
    body,
    options,
  );
}

/** Delete a scheduled task. */
export function deleteTask(taskId: string, options: ApiOptions = {}): Promise<void> {
  return request<void>(
    "DELETE",
    `/tasks/${encodeURIComponent(taskId)}`,
    undefined,
    options,
  );
}

/** Make a scheduled task due for the next worker scan. */
export function triggerTask(taskId: string, options: ApiOptions = {}): Promise<ScheduledTask> {
  return request<ScheduledTask>(
    "POST",
    `/tasks/${encodeURIComponent(taskId)}/run-now`,
    {},
    options,
  );
}

/** List custom data-source connectors in the active space. */
export function listConnectors(options: ApiOptions = {}): Promise<ScheduledTask[]> {
  return request<ScheduledTask[]>("GET", "/connectors", undefined, options);
}

/** Create a webhook connector bound to an Agent. */
export function createConnector(
  input: ConnectorInput,
  options: ApiOptions = {},
): Promise<CreatedConnector> {
  return request<CreatedConnector>(
    "POST",
    "/connectors",
    definedFields({
      name: input.name,
      prompt: input.prompt,
      agent_id: input.agent_id,
      model: input.model,
      project_id: input.project_id ?? undefined,
      enabled: input.enabled,
    }),
    options,
  );
}

/** Update a connector's name, prompt, Agent binding or enabled state. */
export function updateConnector(
  connectorId: string,
  patch: Partial<ConnectorInput>,
  options: ApiOptions = {},
): Promise<ScheduledTask> {
  return request<ScheduledTask>(
    "PATCH",
    `/connectors/${encodeURIComponent(connectorId)}`,
    definedFields({
      name: patch.name,
      prompt: patch.prompt,
      agent_id: patch.agent_id,
      model: patch.model,
      enabled: patch.enabled,
    }),
    options,
  );
}

/** Delete one connector. */
export function deleteConnector(connectorId: string, options: ApiOptions = {}): Promise<void> {
  return request<void>(
    "DELETE",
    `/connectors/${encodeURIComponent(connectorId)}`,
    undefined,
    options,
  );
}

/** Rotate the connector webhook token; the plaintext path is returned once. */
export function rotateConnectorToken(
  connectorId: string,
  options: ApiOptions = {},
): Promise<CreatedTaskWebhook> {
  return request<CreatedTaskWebhook>(
    "POST",
    `/connectors/${encodeURIComponent(connectorId)}/rotate-token`,
    {},
    options,
  );
}

/** Queue one connector run immediately. */
export function triggerConnector(
  connectorId: string,
  options: ApiOptions = {},
): Promise<ScheduledTask> {
  return request<ScheduledTask>(
    "POST",
    `/connectors/${encodeURIComponent(connectorId)}/trigger`,
    {},
    options,
  );
}

/** Create or rotate a task's webhook URL; the token is returned only once. */
export function createTaskWebhook(
  taskId: string,
  options: ApiOptions = {},
): Promise<CreatedTaskWebhook> {
  return request<CreatedTaskWebhook>(
    "POST",
    `/tasks/${encodeURIComponent(taskId)}/webhook`,
    undefined,
    options,
  );
}

/** Revoke a task's active webhook URL. */
export function revokeTaskWebhook(
  taskId: string,
  options: ApiOptions = {},
): Promise<TaskWebhook> {
  return request<TaskWebhook>(
    "DELETE",
    `/tasks/${encodeURIComponent(taskId)}/webhook`,
    undefined,
    options,
  );
}

/** Create a revocable public share link for a task template. */
export function createTaskShare(
  taskId: string,
  expiresInHours?: number,
  options: ApiOptions = {},
): Promise<CreatedTaskShare> {
  return request<CreatedTaskShare>(
    "POST",
    `/tasks/${encodeURIComponent(taskId)}/shares`,
    definedFields({ expires_in_hours: expiresInHours }),
    options,
  );
}

/** List share metadata for one task. */
export function listTaskShares(
  taskId: string,
  options: ApiOptions = {},
): Promise<TaskShare[]> {
  return request<TaskShare[]>(
    "GET",
    `/tasks/${encodeURIComponent(taskId)}/shares`,
    undefined,
    options,
  );
}

/** Revoke one task share link. */
export function revokeTaskShare(
  shareId: string,
  options: ApiOptions = {},
): Promise<TaskShare> {
  return request<TaskShare>(
    "DELETE",
    `/task-shares/${encodeURIComponent(shareId)}`,
    undefined,
    options,
  );
}

/** Import a shared task template into the caller's active space. */
export function importTaskShare(
  token: string,
  options: ApiOptions = {},
): Promise<ScheduledTask> {
  return request<ScheduledTask>(
    "POST",
    `/task-shares/${encodeURIComponent(token)}/import`,
    {},
    options,
  );
}

/** List canvas artifacts for a session. */
export async function listArtifacts(
  sessionId: string,
  options: ApiOptions = {},
): Promise<Artifact[]> {
  const data = await request<Artifact[] | { artifacts?: Artifact[] }>(
    "GET",
    `/sessions/${encodeURIComponent(sessionId)}/artifacts`,
    undefined,
    options,
  );
  return Array.isArray(data) ? data : (data?.artifacts ?? []);
}

/** List collaborative comments on one canvas artifact. */
export function listArtifactComments(
  artifactId: string,
  options: ApiOptions = {},
): Promise<ArtifactComment[]> {
  return request<ArtifactComment[]>(
    "GET",
    `/artifacts/${encodeURIComponent(artifactId)}/comments`,
    undefined,
    options,
  );
}

/** Add a comment; mentioning @ChatGPT triggers an agent run. */
export function createArtifactComment(
  artifactId: string,
  body: string,
  options: ApiOptions = {},
): Promise<CreateArtifactCommentResult> {
  return request<CreateArtifactCommentResult>(
    "POST",
    `/artifacts/${encodeURIComponent(artifactId)}/comments`,
    { body },
    options,
  );
}

/** Resolve or reopen one artifact comment. */
export function resolveArtifactComment(
  artifactId: string,
  commentId: string,
  resolved: boolean,
  options: ApiOptions = {},
): Promise<ArtifactComment> {
  return request<ArtifactComment>(
    "PATCH",
    `/artifacts/${encodeURIComponent(artifactId)}/comments/${encodeURIComponent(commentId)}`,
    { resolved },
    options,
  );
}

/** Delete one artifact comment. */
export function deleteArtifactComment(
  artifactId: string,
  commentId: string,
  options: ApiOptions = {},
): Promise<void> {
  return request<void>(
    "DELETE",
    `/artifacts/${encodeURIComponent(artifactId)}/comments/${encodeURIComponent(commentId)}`,
    undefined,
    options,
  );
}

/** List recent canvas pages across the caller's space. */
export async function listSpaceArtifacts(
  limit = 100,
  options: ApiOptions = {},
): Promise<Artifact[]> {
  const data = await request<Artifact[] | { artifacts?: Artifact[] }>(
    "GET",
    withQuery("/artifacts", [["limit", limit]]),
    undefined,
    options,
  );
  return Array.isArray(data) ? data : (data?.artifacts ?? []);
}

/** Save a new canvas artifact. */
export function createArtifact(
  sessionId: string,
  input: CreateArtifactInput,
  options: ApiOptions = {},
): Promise<Artifact> {
  const body = definedFields({
    title: input.title,
    kind: input.kind,
    language: input.language,
    content: input.content,
    message_id: input.message_id,
  });
  return request<Artifact>(
    "POST",
    `/sessions/${encodeURIComponent(sessionId)}/artifacts`,
    body,
    options,
  );
}

/** Load one artifact. */
export function getArtifact(artifactId: string, options: ApiOptions = {}): Promise<Artifact> {
  return request<Artifact>(
    "GET",
    `/artifacts/${encodeURIComponent(artifactId)}`,
    undefined,
    options,
  );
}

/** Edit an artifact; the server increments its version. */
export function updateArtifact(
  artifactId: string,
  patch: UpdateArtifactInput,
  options: ApiOptions = {},
): Promise<Artifact> {
  const body = definedFields({
    title: patch.title,
    language: patch.language,
    content: patch.content,
  });
  return request<Artifact>(
    "PATCH",
    `/artifacts/${encodeURIComponent(artifactId)}`,
    body,
    options,
  );
}

/** List stored revisions of an artifact, newest first. */
export async function listArtifactVersions(
  artifactId: string,
  options: ApiOptions = {},
): Promise<ArtifactVersion[]> {
  const data = await request<ArtifactVersion[] | { versions?: ArtifactVersion[] }>(
    "GET",
    `/artifacts/${encodeURIComponent(artifactId)}/versions`,
    undefined,
    options,
  );
  return Array.isArray(data) ? data : (data?.versions ?? []);
}

/** Restore an earlier artifact revision as a new latest version. */
export function restoreArtifactVersion(
  artifactId: string,
  version: number,
  options: ApiOptions = {},
): Promise<Artifact> {
  return request<Artifact>(
    "POST",
    `/artifacts/${encodeURIComponent(artifactId)}/versions/${version}/restore`,
    {},
    options,
  );
}

/** Delete an artifact. */
export function deleteArtifact(artifactId: string, options: ApiOptions = {}): Promise<void> {
  return request<void>(
    "DELETE",
    `/artifacts/${encodeURIComponent(artifactId)}`,
    undefined,
    options,
  );
}

/** Create a revocable public share link for a Canvas artifact. */
export function createArtifactShare(
  artifactId: string,
  expiresInHours?: number,
  options: ApiOptions = {},
): Promise<CreatedArtifactShare> {
  return request<CreatedArtifactShare>(
    "POST",
    `/artifacts/${encodeURIComponent(artifactId)}/shares`,
    definedFields({ expires_in_hours: expiresInHours }),
    options,
  );
}

/** Mint a short-lived bearer download link for a Canvas artifact. */
export function createArtifactExport(
  artifactId: string,
  format: ArtifactExport["format"] = "original",
  expiresInSeconds?: number,
  options: ApiOptions = {},
): Promise<ArtifactExport> {
  return request<ArtifactExport>(
    "POST",
    `/artifacts/${encodeURIComponent(artifactId)}/exports`,
    definedFields({
      format,
      expires_in_seconds: expiresInSeconds,
    }),
    options,
  );
}

/** List share links for one Canvas artifact. */
export function listArtifactShares(
  artifactId: string,
  options: ApiOptions = {},
): Promise<ArtifactShare[]> {
  return request<ArtifactShare[]>(
    "GET",
    `/artifacts/${encodeURIComponent(artifactId)}/shares`,
    undefined,
    options,
  );
}

/** Revoke an artifact share link. */
export function revokeArtifactShare(
  shareId: string,
  options: ApiOptions = {},
): Promise<ArtifactShare> {
  return request<ArtifactShare>(
    "DELETE",
    `/artifact-shares/${encodeURIComponent(shareId)}`,
    undefined,
    options,
  );
}

/** Resolve a public Canvas artifact without authentication. */
export function getPublicArtifactShare(
  token: string,
  options: ApiOptions = {},
): Promise<PublicArtifactShare> {
  return request<PublicArtifactShare>(
    "GET",
    `/artifact-shares/${encodeURIComponent(token)}/json`,
    undefined,
    options,
  );
}

/** Import a shared Canvas artifact into a new local session. */
export function importArtifactShare(
  token: string,
  options: ApiOptions = {},
): Promise<ImportedArtifactShare> {
  return request<ImportedArtifactShare>(
    "POST",
    `/artifact-shares/${encodeURIComponent(token)}/import`,
    {},
    options,
  );
}

/** Load the Site metadata published for an artifact. */
export function getArtifactSite(
  artifactId: string,
  options: ApiOptions = {},
): Promise<Site | null> {
  return request<Site | null>(
    "GET",
    `/artifacts/${encodeURIComponent(artifactId)}/site`,
    undefined,
    options,
  );
}

/** Publish or update a Site from the saved artifact. */
export function publishArtifactSite(
  artifactId: string,
  input: PublishSiteInput = {},
  options: ApiOptions = {},
): Promise<Site> {
  return request<Site>(
    "POST",
    `/artifacts/${encodeURIComponent(artifactId)}/site`,
    definedFields({
      title: input.title,
      description: input.description,
    }),
    options,
  );
}

/** Unpublish the Site of an artifact. */
export function unpublishArtifactSite(
  artifactId: string,
  options: ApiOptions = {},
): Promise<void> {
  return request<void>(
    "DELETE",
    `/artifacts/${encodeURIComponent(artifactId)}/site`,
    undefined,
    options,
  );
}

/** List published Sites in the active space. */
export function listSites(options: ApiOptions = {}): Promise<Site[]> {
  return request<Site[]>("GET", "/sites", undefined, options);
}

/** Remix a public Site into a new session and editable artifact. */
export function remixSite(
  slug: string,
  options: ApiOptions = {},
): Promise<ImportedArtifactShare> {
  return request<ImportedArtifactShare>(
    "POST",
    `/sites/${encodeURIComponent(slug)}/remix`,
    {},
    options,
  );
}

/** Load the caller's thumbs up/down ratings for a session. */
export function listMessageFeedback(
  sessionId: string,
  options: ApiOptions = {},
): Promise<MessageFeedback[]> {
  return request<MessageFeedback[]>(
    "GET",
    `/sessions/${encodeURIComponent(sessionId)}/feedback`,
    undefined,
    options,
  );
}

/** Set or clear one message's feedback rating. */
export function setMessageFeedback(
  messageId: string,
  rating: FeedbackRating | null,
  reason = "",
  options: ApiOptions = {},
): Promise<MessageFeedback | null> {
  return request<MessageFeedback | null>(
    "PUT",
    `/messages/${encodeURIComponent(messageId)}/feedback`,
    { rating, reason },
    options,
  );
}

/** List read-only share links for a session. */
export function listSessionShares(
  sessionId: string,
  options: ApiOptions = {},
): Promise<SessionShare[]> {
  return request<SessionShare[]>(
    "GET",
    `/sessions/${encodeURIComponent(sessionId)}/shares`,
    undefined,
    options,
  );
}

/** Create a new read-only share link. */
export function createSessionShare(
  sessionId: string,
  expiresInHours?: number,
  options: ApiOptions = {},
): Promise<CreatedSessionShare> {
  return request<CreatedSessionShare>(
    "POST",
    `/sessions/${encodeURIComponent(sessionId)}/shares`,
    definedFields({ expires_in_hours: expiresInHours }),
    options,
  );
}

/** Revoke an existing share link. */
export function revokeSessionShare(
  shareId: string,
  options: ApiOptions = {},
): Promise<SessionShare> {
  return request<SessionShare>(
    "DELETE",
    `/shares/${encodeURIComponent(shareId)}`,
    undefined,
    options,
  );
}

/** Ask the gateway to cancel a run (`POST /runs/{runId}/cancel`). */
export function cancelRun(runId: string, options: ApiOptions = {}): Promise<Run | undefined> {
  return request<Run | undefined>(
    "POST",
    `/runs/${encodeURIComponent(runId)}/cancel`,
    {},
    options,
  );
}

/** Load the root run and all descendant runs. */
export function getRunTree(runId: string, options: ApiOptions = {}): Promise<RunTreeNode[]> {
  return request<RunTreeNode[]>(
    "GET",
    `/runs/${encodeURIComponent(runId)}/tree`,
    undefined,
    options,
  );
}

/** List durable tool approvals requested by a run. */
export function listRunApprovals(runId: string, options: ApiOptions = {}): Promise<Approval[]> {
  return request<Approval[]>(
    "GET",
    `/runs/${encodeURIComponent(runId)}/approvals`,
    undefined,
    options,
  );
}

/** Approve or deny a pending tool call. */
export function decideApproval(
  approvalId: string,
  decision: "approved" | "denied",
  options: ApiOptions = {},
): Promise<Approval> {
  return request<Approval>(
    "POST",
    `/approvals/${encodeURIComponent(approvalId)}`,
    { decision },
    options,
  );
}

/** List the user's cloud computers (`GET /computers`). */
export async function listComputers(options: ApiOptions = {}): Promise<Computer[]> {
  const data = await request<Computer[] | { computers?: Computer[] }>(
    "GET",
    "/computers",
    undefined,
    options,
  );
  if (Array.isArray(data)) return data;
  return data?.computers ?? [];
}

/** Create a cloud computer (`POST /computers`); over quota is 409 `computer_quota_exceeded`. */
export function createComputer(
  input: CreateComputerInput = {},
  options: ApiOptions = {},
): Promise<Computer> {
  const body = definedFields({
    name: input.name && input.name.length > 0 ? input.name : undefined,
    image: input.image && input.image.length > 0 ? input.image : undefined,
    cpu_limit: input.cpu_limit,
    memory_mb: input.memory_mb,
    environment_id: input.environment_id,
  });
  return request<Computer>("POST", "/computers", body, options);
}

/** List reusable cloud environment profiles visible to the caller. */
export function listEnvironmentProfiles(
  options: ApiOptions = {},
): Promise<EnvironmentProfile[]> {
  return request<EnvironmentProfile[]>("GET", "/environments", undefined, options);
}

/** Create one reusable cloud environment profile. */
export function createEnvironmentProfile(
  input: EnvironmentProfileInput,
  options: ApiOptions = {},
): Promise<EnvironmentProfile> {
  return request<EnvironmentProfile>("POST", "/environments", input, options);
}

/** Update one reusable cloud environment profile. */
export function updateEnvironmentProfile(
  id: string,
  input: EnvironmentProfileInput,
  options: ApiOptions = {},
): Promise<EnvironmentProfile> {
  return request<EnvironmentProfile>(
    "PATCH",
    `/environments/${encodeURIComponent(id)}`,
    input,
    options,
  );
}

/** Delete one reusable cloud environment profile. */
export function deleteEnvironmentProfile(
  id: string,
  options: ApiOptions = {},
): Promise<void> {
  return request<void>(
    "DELETE",
    `/environments/${encodeURIComponent(id)}`,
    undefined,
    options,
  );
}

/** List the caller's personal environment-secret names. */
export function listEnvironmentSecrets(
  options: ApiOptions = {},
): Promise<EnvironmentSecret[]> {
  return request<EnvironmentSecret[]>(
    "GET",
    "/me/environment-secrets",
    undefined,
    options,
  );
}

/** Create or replace one personal environment secret. */
export function upsertEnvironmentSecret(
  name: string,
  value: string,
  options: ApiOptions = {},
): Promise<EnvironmentSecret> {
  return request<EnvironmentSecret>(
    "PUT",
    `/me/environment-secrets/${encodeURIComponent(name)}`,
    { value },
    options,
  );
}

/** Delete one personal environment secret. */
export function deleteEnvironmentSecret(
  name: string,
  options: ApiOptions = {},
): Promise<void> {
  return request<void>(
    "DELETE",
    `/me/environment-secrets/${encodeURIComponent(name)}`,
    undefined,
    options,
  );
}

/** Read one cloud computer (`GET /computers/{id}`). */
export function getComputer(computerId: string, options: ApiOptions = {}): Promise<Computer> {
  return request<Computer>(
    "GET",
    `/computers/${encodeURIComponent(computerId)}`,
    undefined,
    options,
  );
}

/** Delete a cloud computer (`DELETE /computers/{id}`); idempotent 204. */
export function deleteComputer(computerId: string, options: ApiOptions = {}): Promise<void> {
  return request<void>(
    "DELETE",
    `/computers/${encodeURIComponent(computerId)}`,
    undefined,
    options,
  );
}

/** List a workspace directory on a cloud computer. */
export function listComputerFiles(
  computerId: string,
  path = ".",
  options: ApiOptions = {},
): Promise<FsListing> {
  const target = withQuery(
    `/computers/${encodeURIComponent(computerId)}/fs`,
    [["path", path]],
  );
  return request<FsListing>("GET", target, undefined, options);
}

/** Read a workspace file on a cloud computer. */
export function readComputerFile(
  computerId: string,
  path: string,
  options: ApiOptions = {},
): Promise<FsContent> {
  const target = withQuery(
    `/computers/${encodeURIComponent(computerId)}/fs/read`,
    [["path", path]],
  );
  return request<FsContent>("GET", target, undefined, options);
}

/** Write a workspace file on a cloud computer. */
export function writeComputerFile(
  computerId: string,
  path: string,
  content: string,
  options: ApiOptions = {},
): Promise<void> {
  return request<void>(
    "PUT",
    `/computers/${encodeURIComponent(computerId)}/fs/write`,
    { path, content },
    options,
  );
}

/** Run a shell command on a cloud computer. */
export function execComputerCommand(
  computerId: string,
  command: string,
  cwd = ".",
  options: ApiOptions = {},
): Promise<ExecResult> {
  return request<ExecResult>(
    "POST",
    `/computers/${encodeURIComponent(computerId)}/exec`,
    { command, cwd },
    options,
  );
}

export interface ComputerBrowserRequest {
  action:
    | "open"
    | "snapshot"
    | "click"
    | "type"
    | "key"
    | "scroll"
    | "back"
    | "forward"
    | "screenshot";
  url?: string;
  ref?: string;
  selector?: string;
  text?: string;
  key?: string;
  amount?: number;
  full_page?: boolean;
}

export interface ComputerBrowserElement {
  ref: string;
  tag: string;
  input_type?: string;
  role?: string;
  text: string;
  href?: string;
  placeholder?: string;
  value?: string;
}

export interface ComputerBrowserResult {
  action: string;
  url: string;
  title: string;
  text: string;
  elements: ComputerBrowserElement[];
  screenshot_png_base64?: string | null;
}

/** Control the headless browser inside a cloud computer. */
export function controlComputerBrowser(
  computerId: string,
  input: ComputerBrowserRequest,
  options: ApiOptions = {},
): Promise<ComputerBrowserResult> {
  return request<ComputerBrowserResult>(
    "POST",
    `/computers/${encodeURIComponent(computerId)}/browser`,
    definedFields(input),
    options,
  );
}

/**
 * The WebSocket URL of a computer's terminal. The bearer token travels as
 * `?token=` because the global `WebSocket` constructor takes no headers.
 * `https://` maps to `wss://` and `http://` to `ws://`.
 */
export function computerTerminalUrl(
  computerId: string,
  token: string,
  baseUrl: string = apiBaseUrl(),
  spaceId: string | null = null,
): string {
  const base = baseUrl.replace(/\/+$/, "");
  const wsBase = base.replace(/^https:/i, "wss:").replace(/^http:/i, "ws:");
  const space = spaceId ? `&space=${encodeURIComponent(spaceId)}` : "";
  return `${wsBase}/computers/${encodeURIComponent(computerId)}/terminal?token=${encodeURIComponent(token)}${space}`;
}

/**
 * Open the terminal WebSocket for a computer and forward decoded frames.
 * The global `WebSocket` is checked against the same `network.hosts` grant
 * as `fetch` (`wss` is checked as `https` GET), so `api.lanting.example`
 * covers it without a new capability.
 */
export async function openComputerTerminal(
  computerId: string,
  handlers: ComputerTerminalHandlers,
  options: ComputerTerminalOptions = {},
): Promise<ComputerTerminalConnection> {
  await ensureClientConfigLoaded();
  const token = await readToken();
  if (!token) {
    throw new ApiError("未登录：未找到访问令牌", 0, "ERR_NO_TOKEN");
  }
  const url = computerTerminalUrl(
    computerId,
    token,
    options.baseUrl ?? apiBaseUrl(),
    await readActiveSpace(),
  );
  const factory = options.socketFactory ?? ((target: string) => new WebSocket(target));
  const socket = factory(url);
  socket.onopen = () => {
    handlers.onOpen?.();
  };
  socket.onmessage = (event) => {
    if (typeof event.data !== "string") return;
    const frame = decodeTerminalFrame(event.data);
    if (frame) handlers.onFrame(frame);
  };
  socket.onerror = (event) => {
    handlers.onError?.(new ApiError(event.message || "终端连接失败", 0, "ERR_TERMINAL_SOCKET"));
  };
  socket.onclose = (event) => {
    handlers.onClose?.({
      code: event.code,
      reason: event.reason,
      clean: event.wasClean,
    });
  };
  return {
    url,
    send(frame: TerminalFrame): void {
      if (socket.readyState !== 1) return;
      socket.send(encodeTerminalFrame(frame));
    },
    close(code?: number, reason?: string): void {
      try {
        socket.close(code, reason);
      } catch {
        // Already closed.
      }
    },
  };
}

/** List the user's collections (`GET /collections`). */
export async function listCollections(
  options: ListCollectionsOptions = {},
): Promise<Collection[]> {
  const data = await request<Collection[] | { collections?: Collection[] }>(
    "GET",
    withQuery("/collections", [["project_id", options.projectId ?? undefined]]),
    undefined,
    options,
  );
  if (Array.isArray(data)) return data;
  return data?.collections ?? [];
}

/** Create a collection (`POST /collections`); an empty name is 400 `empty_name`. */
export function createCollection(
  input: CreateCollectionInput,
  options: ApiOptions = {},
): Promise<Collection> {
  return request<Collection>(
    "POST",
    "/collections",
    definedFields({ name: input.name, project_id: input.project_id ?? undefined }),
    options,
  );
}

/** Rename a collection. */
export function renameCollection(
  collectionId: string,
  name: string,
  options: ApiOptions = {},
): Promise<Collection> {
  return request<Collection>(
    "PATCH",
    `/collections/${encodeURIComponent(collectionId)}`,
    { name },
    options,
  );
}

/** Delete a collection (`DELETE /collections/{id}`); its documents stay. */
export function deleteCollection(collectionId: string, options: ApiOptions = {}): Promise<void> {
  return request<void>(
    "DELETE",
    `/collections/${encodeURIComponent(collectionId)}`,
    undefined,
    options,
  );
}

/** List the user's documents (`GET /documents?collection_id=`). */
export async function listDocuments(
  options: ListDocumentsOptions = {},
): Promise<Document[]> {
  const path = withQuery("/documents", [
    ["collection_id", options.collectionId ?? undefined],
    ["project_id", options.projectId ?? undefined],
  ]);
  const data = await request<Document[] | { documents?: Document[] }>(
    "GET",
    path,
    undefined,
    options,
  );
  if (Array.isArray(data)) return data;
  return data?.documents ?? [];
}

/** Upload a plain-text document (`POST /documents`); stored in `pending`. */
export function createDocument(
  input: CreateDocumentInput,
  options: ApiOptions = {},
): Promise<Document> {
  const body = definedFields({
    collection_id: input.collection_id ?? undefined,
    name: input.name,
    mime: input.mime,
    content: input.content,
    object_key: input.object_key,
    byte_size: input.byte_size,
  });
  return request<Document>("POST", "/documents", body, options);
}

/** Create a presigned S3 PUT URL for a direct document upload. */
export function createDocumentUpload(
  input: { name: string; mime: string; byte_size?: number },
  options: ApiOptions = {},
): Promise<DocumentUpload> {
  return request<DocumentUpload>(
    "POST",
    "/documents/uploads",
    definedFields({
      name: input.name,
      mime: input.mime,
      byte_size: input.byte_size,
    }),
    options,
  );
}

/** Delete a document and its chunks (`DELETE /documents/{id}`). */
export function deleteDocument(documentId: string, options: ApiOptions = {}): Promise<void> {
  return request<void>(
    "DELETE",
    `/documents/${encodeURIComponent(documentId)}`,
    undefined,
    options,
  );
}

/** Upload raw bytes into the caller's personal file library. */
export async function uploadUserFile(
  input: { name: string; mime: string; bytes: Uint8Array },
  options: ApiOptions = {},
): Promise<UserFile> {
  await ensureClientConfigLoaded();
  const token = await readToken();
  if (!token) {
    throw new ApiError("未登录：未找到访问令牌", 0, "ERR_NO_TOKEN");
  }
  const headers: Record<string, string> = {
    Accept: "application/json",
    Authorization: `Bearer ${token}`,
    "Content-Type": input.mime,
  };
  const activeSpace = await Storage.getItem(ACTIVE_SPACE_STORAGE_KEY);
  if (activeSpace?.trim()) {
    headers["X-Lanting-Space"] = activeSpace.trim();
  }
  const base = (options.baseUrl ?? apiBaseUrl()).replace(/\/+$/, "");
  const path = withQuery("/files", [
    ["name", input.name],
    ["mime", input.mime],
  ]);
  const response = await (options.fetchImpl ?? fetch)(`${base}${path}`, {
    method: "POST",
    headers,
    body: input.bytes,
    signal: options.signal,
  });
  if (!response.ok) {
    const { code, detail } = await readError(response);
    throw new ApiError(
      `POST /files 失败（HTTP ${response.status} ${code}）：${detail}`,
      response.status,
      code,
    );
  }
  return (await response.json()) as UserFile;
}

/** List the caller's personal file library. */
export function listUserFiles(
  query: { kind?: UserFileKind; limit?: number; offset?: number } = {},
  options: ApiOptions = {},
): Promise<UserFile[]> {
  return request<UserFile[]>(
    "GET",
    withQuery("/files", [
      ["kind", query.kind],
      ["limit", query.limit],
      ["offset", query.offset],
    ]),
    undefined,
    options,
  );
}

/** Browse the active desktop workspace grant without exposing its absolute path. */
export function listLocalWorkspaceFiles(
  path = "",
  options: ApiOptions = {},
): Promise<FsListing> {
  return request<FsListing>(
    "GET",
    withQuery("/local-executor/files", [["path", path || undefined]]),
    undefined,
    options,
  );
}

/** Read a UTF-8 file from the active desktop workspace grant. */
export function readLocalWorkspaceFile(
  path: string,
  options: ApiOptions = {},
): Promise<{ path: string; content: string; size: number }> {
  return request(
    "GET",
    withQuery("/local-executor/files/read", [["path", path]]),
    undefined,
    options,
  );
}

/** Load one personal file library item. */
export function getUserFile(id: string, options: ApiOptions = {}): Promise<UserFile> {
  return request<UserFile>(
    "GET",
    `/files/${encodeURIComponent(id)}`,
    undefined,
    options,
  );
}

/** Mint a short-lived download link for a personal file library item. */
export function createUserFileExport(
  fileId: string,
  options: ApiOptions = {},
): Promise<UserFileExport> {
  return request<UserFileExport>(
    "POST",
    `/files/${encodeURIComponent(fileId)}/exports`,
    {},
    options,
  );
}

/** Delete one personal file library item and its stored object. */
export function deleteUserFile(id: string, options: ApiOptions = {}): Promise<void> {
  return request<void>(
    "DELETE",
    `/files/${encodeURIComponent(id)}`,
    undefined,
    options,
  );
}

/** Hybrid knowledge search (`GET /knowledge/search?q=&collection_id=&top_k=`). */
export async function searchKnowledge(
  query: string,
  options: SearchKnowledgeOptions = {},
): Promise<SearchHit[]> {
  const path = withQuery("/knowledge/search", [
    ["q", query],
    ["collection_id", options.collectionId ?? undefined],
    ["project_id", options.projectId ?? undefined],
    ["top_k", options.topK],
  ]);
  const data = await request<SearchHit[] | { hits?: SearchHit[] }>(
    "GET",
    path,
    undefined,
    options,
  );
  if (Array.isArray(data)) return data;
  return data?.hits ?? [];
}

/** Open the source citation for one knowledge chunk. */
export function getCitation(chunkId: string, options: ApiOptions = {}): Promise<Citation> {
  return request<Citation>(
    "GET",
    `/chunks/${encodeURIComponent(chunkId)}`,
    undefined,
    options,
  );
}

/** List long-term memories. */
export function listMemories(options: ApiOptions = {}): Promise<Memory[]> {
  return request<Memory[]>("GET", "/memories", undefined, options);
}

/** Create one long-term memory. */
export function createMemory(
  input: { scope: MemoryScope; content: string; pinned?: boolean; project_id?: string },
  options: ApiOptions = {},
): Promise<Memory> {
  return request<Memory>("POST", "/memories", definedFields(input), options);
}

/** Update one long-term memory. */
export function updateMemory(
  memoryId: string,
  patch: { content?: string; pinned?: boolean },
  options: ApiOptions = {},
): Promise<Memory> {
  return request<Memory>(
    "PATCH",
    `/memories/${encodeURIComponent(memoryId)}`,
    definedFields(patch),
    options,
  );
}

/** Delete one long-term memory. */
export function deleteMemory(memoryId: string, options: ApiOptions = {}): Promise<void> {
  return request<void>(
    "DELETE",
    `/memories/${encodeURIComponent(memoryId)}`,
    undefined,
    options,
  );
}

/** Copy a public conversation into the current space so it can continue. */
export function forkSessionShare(
  token: string,
  options: ApiOptions = {},
): Promise<Session> {
  return request<Session>(
    "POST",
    `/shares/${encodeURIComponent(token)}/fork`,
    {},
    options,
  );
}

/** List configured agents. */
export function listAgents(options: ApiOptions = {}): Promise<Agent[]> {
  return request<Agent[]>("GET", "/agents", undefined, options);
}

/** Draft an editable Agent configuration from a natural-language description. */
export function draftAgent(
  input: { description: string; model?: string },
  options: ApiOptions = {},
): Promise<AgentDraft> {
  return request<AgentDraft>(
    "POST",
    "/agent-builder/draft",
    definedFields(input),
    options,
  );
}

/** Create a configured agent. */
export function createAgent(
  input: {
    name: string;
    role?: string;
    description?: string;
    system_prompt?: string;
    model: string;
    tools?: string[];
    skills?: string[];
    mcp_server_ids?: string[];
    budget?: unknown;
    conversation_starters?: string[];
    knowledge_collection_ids?: string[];
    actions?: AgentActionInput[];
    visibility?: AgentVisibility;
  },
  options: ApiOptions = {},
): Promise<Agent> {
  return request<Agent>("POST", "/agents", definedFields(input), options);
}

/** Update an agent definition. */
export function updateAgent(
  agentId: string,
  patch: {
    role?: string;
    name?: string;
    description?: string;
    system_prompt?: string;
    model?: string;
    tools?: string[];
    skills?: string[];
    mcp_server_ids?: string[];
    budget?: unknown;
    conversation_starters?: string[];
    knowledge_collection_ids?: string[];
    actions?: AgentActionInput[];
    enabled?: boolean;
    visibility?: AgentVisibility;
  },
  options: ApiOptions = {},
): Promise<Agent> {
  return request<Agent>(
    "PATCH",
    `/agents/${encodeURIComponent(agentId)}`,
    definedFields(patch),
    options,
  );
}

/** Parse an OpenAPI 3 JSON object or JSON/YAML string into Agent Actions. */
export function importAgentActions(
  openapi: unknown,
  baseUrl?: string,
  options: ApiOptions = {},
): Promise<AgentActionInput[]> {
  return request<AgentActionInput[]>(
    "POST",
    "/agent-actions/openapi",
    definedFields({ openapi, base_url: baseUrl }),
    options,
  );
}

/** List immutable revisions of one agent. */
export function listAgentVersions(
  agentId: string,
  options: ApiOptions = {},
): Promise<AgentVersion[]> {
  return request<AgentVersion[]>(
    "GET",
    `/agents/${encodeURIComponent(agentId)}/versions`,
    undefined,
    options,
  );
}

/** Restore an earlier revision as a new current revision. */
export function restoreAgentVersion(
  agentId: string,
  version: number,
  options: ApiOptions = {},
): Promise<Agent> {
  return request<Agent>(
    "POST",
    `/agents/${encodeURIComponent(agentId)}/versions/${version}/restore`,
    {},
    options,
  );
}

/** Start OAuth authorization for one Agent Action as the current user. */
export function startAgentActionOAuth(
  agentId: string,
  actionName: string,
  options: ApiOptions = {},
): Promise<AgentActionOAuthStart> {
  return request<AgentActionOAuthStart>(
    "POST",
    `/agents/${encodeURIComponent(agentId)}/actions/${encodeURIComponent(actionName)}/oauth/start`,
    undefined,
    options,
  );
}

/** Disconnect the current user's OAuth grant for one Agent Action. */
export function disconnectAgentActionOAuth(
  agentId: string,
  actionName: string,
  options: ApiOptions = {},
): Promise<Agent> {
  return request<Agent>(
    "DELETE",
    `/agents/${encodeURIComponent(agentId)}/actions/${encodeURIComponent(actionName)}/oauth`,
    undefined,
    options,
  );
}

/** Create a revocable public share link for an Agent. */
export function createAgentShare(
  agentId: string,
  expiresInHours?: number,
  options: ApiOptions = {},
): Promise<CreatedAgentShare> {
  return request<CreatedAgentShare>(
    "POST",
    `/agents/${encodeURIComponent(agentId)}/shares`,
    definedFields({ expires_in_hours: expiresInHours }),
    options,
  );
}

/** List share links for one Agent. */
export function listAgentShares(
  agentId: string,
  options: ApiOptions = {},
): Promise<AgentShare[]> {
  return request<AgentShare[]>(
    "GET",
    `/agents/${encodeURIComponent(agentId)}/shares`,
    undefined,
    options,
  );
}

/** Revoke an Agent share link. */
export function revokeAgentShare(
  shareId: string,
  options: ApiOptions = {},
): Promise<AgentShare> {
  return request<AgentShare>(
    "DELETE",
    `/agent-shares/${encodeURIComponent(shareId)}`,
    undefined,
    options,
  );
}

/** Resolve a public Agent profile without authentication. */
export function getPublicAgentShare(
  token: string,
  options: ApiOptions = {},
): Promise<PublicAgentShare> {
  return request<PublicAgentShare>(
    "GET",
    `/agent-shares/${encodeURIComponent(token)}/json`,
    undefined,
    options,
  );
}

/** Install a shared Agent into the current space. */
export function installAgentShare(
  token: string,
  options: ApiOptions = {},
): Promise<Agent> {
  return request<Agent>(
    "POST",
    `/agent-shares/${encodeURIComponent(token)}/install`,
    {},
    options,
  );
}

/** Delete an agent. */
export function deleteAgent(agentId: string, options: ApiOptions = {}): Promise<void> {
  return request<void>(
    "DELETE",
    `/agents/${encodeURIComponent(agentId)}`,
    undefined,
    options,
  );
}

/** List MCP registrations of the current space. */
export function listMcpServers(options: ApiOptions = {}): Promise<McpServer[]> {
  return request<McpServer[]>("GET", "/mcp-servers", undefined, options);
}

/** Execute one MCP tool requested by an interactive MCP App Widget. */
export function callMcpAppTool(
  input: {
    name: string;
    arguments: Record<string, unknown>;
    approved?: boolean;
  },
  options: ApiOptions = {},
): Promise<unknown> {
  return request<unknown>("POST", "/mcp-apps/call", input, options);
}

/** Register an HTTP or stdio MCP server. */
export function createMcpServer(
  input: CreateMcpServerInput,
  options: ApiOptions = {},
): Promise<McpServer> {
  return request<McpServer>("POST", "/mcp-servers", definedFields(input), options);
}

/** Update tool allowlist, approval policy or enabled state. */
export function updateMcpServer(
  id: string,
  patch: UpdateMcpServerInput,
  options: ApiOptions = {},
): Promise<McpServer> {
  return request<McpServer>(
    "PATCH",
    `/mcp-servers/${encodeURIComponent(id)}`,
    definedFields(patch),
    options,
  );
}

/** Delete an MCP registration. */
export function deleteMcpServer(id: string, options: ApiOptions = {}): Promise<void> {
  return request<void>(
    "DELETE",
    `/mcp-servers/${encodeURIComponent(id)}`,
    undefined,
    options,
  );
}

/** Start an OAuth authorization flow for an MCP server account. */
export function startMcpOAuth(
  id: string,
  input: { label?: string; account_hint?: string } = {},
  options: ApiOptions = {},
): Promise<McpOAuthStart> {
  return request<McpOAuthStart>(
    "POST",
    `/mcp-servers/${encodeURIComponent(id)}/oauth/start`,
    definedFields(input),
    options,
  );
}

/** Remove the stored OAuth token from an MCP server. */
export function disconnectMcpOAuth(
  id: string,
  options: ApiOptions = {},
): Promise<McpServer> {
  return request<McpServer>(
    "DELETE",
    `/mcp-servers/${encodeURIComponent(id)}/oauth`,
    undefined,
    options,
  );
}

/** Select the default OAuth account for future runs. */
export function setDefaultMcpOAuthAccount(
  id: string,
  connectionId: string,
  options: ApiOptions = {},
): Promise<McpServer> {
  return request<McpServer>(
    "PUT",
    `/mcp-servers/${encodeURIComponent(id)}/oauth/${encodeURIComponent(connectionId)}/default`,
    {},
    options,
  );
}

/** Disconnect one OAuth account from an MCP server. */
export function disconnectMcpOAuthAccount(
  id: string,
  connectionId: string,
  options: ApiOptions = {},
): Promise<McpServer> {
  return request<McpServer>(
    "DELETE",
    `/mcp-servers/${encodeURIComponent(id)}/oauth/${encodeURIComponent(connectionId)}`,
    undefined,
    options,
  );
}

/** Load the current user's GitHub connection in the active space. */
export function getGitHubConnection(
  options: ApiOptions = {},
): Promise<GitHubConnection> {
  return request<GitHubConnection>("GET", "/github/connection", undefined, options);
}

/** Validate and encrypt a GitHub personal access token. */
export function connectGitHub(
  token: string,
  baseUrl?: string | null,
  options: ApiOptions = {},
): Promise<GitHubConnection> {
  return request<GitHubConnection>(
    "PUT",
    "/github/connection",
    { token, base_url: baseUrl || undefined },
    options,
  );
}

/** Remove the current user's stored GitHub token. */
export function disconnectGitHub(
  options: ApiOptions = {},
): Promise<GitHubConnection> {
  return request<GitHubConnection>(
    "DELETE",
    "/github/connection",
    undefined,
    options,
  );
}

/** Load the current user's GitLab connection in the active space. */
export function getGitLabConnection(
  options: ApiOptions = {},
): Promise<GitLabConnection> {
  return request<GitLabConnection>("GET", "/gitlab/connection", undefined, options);
}

/** Validate and store a personal GitLab access token. */
export function connectGitLab(
  token: string,
  baseUrl?: string | null,
  options: ApiOptions = {},
): Promise<GitLabConnection> {
  return request<GitLabConnection>(
    "PUT",
    "/gitlab/connection",
    { token, base_url: baseUrl || undefined },
    options,
  );
}

/** Remove the current user's stored GitLab token. */
export function disconnectGitLab(
  options: ApiOptions = {},
): Promise<GitLabConnection> {
  return request<GitLabConnection>(
    "DELETE",
    "/gitlab/connection",
    undefined,
    options,
  );
}

/** List managed MCP lifecycle hooks in the active space. */
export function listAgentHooks(options: ApiOptions = {}): Promise<AgentHook[]> {
  return request<AgentHook[]>("GET", "/hooks", undefined, options);
}

/** Create one managed MCP lifecycle hook. */
export function createAgentHook(
  input: AgentHookInput,
  options: ApiOptions = {},
): Promise<AgentHook> {
  return request<AgentHook>("POST", "/hooks", input, options);
}

/** Replace one managed MCP lifecycle hook. */
export function updateAgentHook(
  id: string,
  input: AgentHookInput,
  options: ApiOptions = {},
): Promise<AgentHook> {
  return request<AgentHook>(
    "PUT",
    `/hooks/${encodeURIComponent(id)}`,
    input,
    options,
  );
}

/** Delete one managed MCP lifecycle hook. */
export function deleteAgentHook(
  id: string,
  options: ApiOptions = {},
): Promise<void> {
  return request<void>(
    "DELETE",
    `/hooks/${encodeURIComponent(id)}`,
    undefined,
    options,
  );
}

/** List imported skills. */
export function listSkills(options: ApiOptions = {}): Promise<Skill[]> {
  return request<Skill[]>("GET", "/skills", undefined, options);
}

/** Import a Git repository or one SKILL.md payload. */
export function importSkills(
  input: {
    repository_url?: string;
    markdown?: string;
    zip_base64?: string;
    zip_name?: string;
  },
  options: ApiOptions = {},
): Promise<Skill[]> {
  return request<Skill[]>("POST", "/skills/import", definedFields(input), options);
}

/** Edit an imported skill's metadata, instructions or enabled state. */
export function updateSkill(
  id: string,
  patch: {
    name?: string;
    description?: string;
    version?: string;
    body?: string;
    enabled?: boolean;
  },
  options: ApiOptions = {},
): Promise<Skill> {
  return request<Skill>(
    "PATCH",
    `/skills/${encodeURIComponent(id)}`,
    definedFields(patch),
    options,
  );
}

/** Delete an imported skill. */
export function deleteSkill(id: string, options: ApiOptions = {}): Promise<void> {
  return request<void>(
    "DELETE",
    `/skills/${encodeURIComponent(id)}`,
    undefined,
    options,
  );
}

/** Read the current space policy. */
export function getSpaceSettings(options: ApiOptions = {}): Promise<SpaceSettings> {
  return request<SpaceSettings>("GET", "/space/settings", undefined, options);
}

export interface SpacePolicyUpdate {
  allowedIpCidrs?: string[];
  agentStoreBrowsingEnabled?: boolean;
  agentStorePublishingEnabled?: boolean;
  defaultModel?: string | null;
  embeddingModel?: string | null;
  speechModel?: string | null;
  transcriptionModel?: string | null;
  workspaceInstructions?: string;
  retentionDays?: number | null;
  runQuotaPerDay?: number | null;
  memberRunQuotaPerDay?: number | null;
  legalHold?: boolean;
  legalHoldReason?: string;
}

/** Update the space model allowlist, retention and legal hold policy. */
export function updateSpaceSettings(
  allowedModels?: string[],
  policy: SpacePolicyUpdate = {},
  options: ApiOptions = {},
): Promise<SpaceSettings> {
  return request<SpaceSettings>(
    "PATCH",
    "/space/settings",
    {
      ...(allowedModels !== undefined ? { allowed_models: allowedModels } : {}),
      ...(policy.allowedIpCidrs !== undefined
        ? { allowed_ip_cidrs: policy.allowedIpCidrs }
        : {}),
      ...(policy.agentStoreBrowsingEnabled !== undefined
        ? { agent_store_browsing_enabled: policy.agentStoreBrowsingEnabled }
        : {}),
      ...(policy.agentStorePublishingEnabled !== undefined
        ? { agent_store_publishing_enabled: policy.agentStorePublishingEnabled }
        : {}),
      ...(policy.defaultModel !== undefined
        ? { default_model: policy.defaultModel }
        : {}),
      ...(policy.embeddingModel !== undefined
        ? { embedding_model: policy.embeddingModel }
        : {}),
      ...(policy.speechModel !== undefined
        ? { speech_model: policy.speechModel }
        : {}),
      ...(policy.transcriptionModel !== undefined
        ? { transcription_model: policy.transcriptionModel }
        : {}),
      ...(policy.workspaceInstructions !== undefined
        ? { workspace_instructions: policy.workspaceInstructions }
        : {}),
      ...(policy.retentionDays !== undefined
        ? { retention_days: policy.retentionDays }
        : {}),
      ...(policy.runQuotaPerDay !== undefined
        ? { run_quota_per_day: policy.runQuotaPerDay }
        : {}),
      ...(policy.memberRunQuotaPerDay !== undefined
        ? { member_run_quota_per_day: policy.memberRunQuotaPerDay }
        : {}),
      ...(policy.legalHold !== undefined ? { legal_hold: policy.legalHold } : {}),
      ...(policy.legalHoldReason !== undefined
        ? { legal_hold_reason: policy.legalHoldReason }
        : {}),
    },
    options,
  );
}

/** List verified-domain auto-join policies for the active space. */
export function listWorkspaceDomains(
  options: ApiOptions = {},
): Promise<WorkspaceDomain[]> {
  return request<WorkspaceDomain[]>("GET", "/space/domains", undefined, options);
}

/** Start DNS verification for a workspace domain. */
export function createWorkspaceDomain(
  domain: string,
  autoJoinRole: WorkspaceDomainRole,
  options: ApiOptions = {},
): Promise<WorkspaceDomain> {
  return request<WorkspaceDomain>(
    "POST",
    "/space/domains",
    { domain, auto_join_role: autoJoinRole },
    options,
  );
}

/** Check the pending DNS TXT record for a workspace domain. */
export function verifyWorkspaceDomain(
  id: string,
  options: ApiOptions = {},
): Promise<WorkspaceDomain> {
  return request<WorkspaceDomain>(
    "POST",
    `/space/domains/${encodeURIComponent(id)}/verify`,
    undefined,
    options,
  );
}

/** Remove a workspace domain policy. */
export function deleteWorkspaceDomain(
  id: string,
  options: ApiOptions = {},
): Promise<void> {
  return request<void>(
    "DELETE",
    `/space/domains/${encodeURIComponent(id)}`,
    undefined,
    options,
  );
}

/** Read the workspace audit streaming configuration. */
export function getAuditWebhook(
  options: ApiOptions = {},
): Promise<AuditWebhook> {
  return request<AuditWebhook>(
    "GET",
    "/space/audit-webhook",
    undefined,
    options,
  );
}

/** Create, update, enable or disable audit streaming. */
export function updateAuditWebhook(
  enabled: boolean,
  url?: string,
  options: ApiOptions = {},
): Promise<AuditWebhook> {
  return request<AuditWebhook>(
    "PUT",
    "/space/audit-webhook",
    {
      enabled,
      ...(url !== undefined ? { url } : {}),
    },
    options,
  );
}

/** Rotate the signing secret and return the new plaintext once. */
export function rotateAuditWebhookSecret(
  options: ApiOptions = {},
): Promise<AuditWebhook> {
  return request<AuditWebhook>(
    "POST",
    "/space/audit-webhook/rotate-secret",
    undefined,
    options,
  );
}

/** Queue one synthetic audit event for delivery. */
export function testAuditWebhook(options: ApiOptions = {}): Promise<void> {
  return request<void>(
    "POST",
    "/space/audit-webhook/test",
    undefined,
    options,
  );
}

/** List built-in lead + expert team templates. */
export function listAgentTemplates(options: ApiOptions = {}): Promise<AgentTemplate[]> {
  return request<AgentTemplate[]>("GET", "/agent-templates", undefined, options);
}

/** Install every agent in a team template. */
export function installAgentTemplate(
  templateId: string,
  options: ApiOptions = {},
): Promise<Agent[]> {
  return request<Agent[]>(
    "POST",
    `/agent-templates/${encodeURIComponent(templateId)}/install`,
    {},
    options,
  );
}

/** Read workspace Agent Store browsing and publishing controls. */
export function getAgentStorePolicy(
  options: ApiOptions = {},
): Promise<AgentStorePolicy> {
  return request<AgentStorePolicy>(
    "GET",
    "/agent-store/policy",
    undefined,
    options,
  );
}

/** Search published Agents in the cross-workspace Agent Store. */
export function listAgentStore(
  query: AgentStoreQuery = {},
  options: ApiOptions = {},
): Promise<AgentStoreListing[]> {
  return request<AgentStoreListing[]>(
    "GET",
    withQuery("/agent-store", [
      ["q", query.q],
      ["category", query.category],
      ["sort", query.sort],
      ["limit", query.limit],
      ["offset", query.offset],
      ["favorites", query.favorites ? true : undefined],
    ]),
    undefined,
    options,
  );
}

/** Build the anonymous shareable Agent Store page URL. */
export function agentStorePublicUrl(listingId: string): string {
  const base = apiBaseUrl().replace(/\/+$/, "");
  return `${base}/agent-store/${encodeURIComponent(listingId)}/public`;
}

/** Load one published Agent Store listing. */
export function getAgentStoreListing(
  listingId: string,
  options: ApiOptions = {},
): Promise<AgentStoreListing> {
  return request<AgentStoreListing>(
    "GET",
    `/agent-store/${encodeURIComponent(listingId)}`,
    undefined,
    options,
  );
}

/** Load the Store listing managed by one source Agent. */
export function getAgentStoreListingForAgent(
  agentId: string,
  options: ApiOptions = {},
): Promise<AgentStoreListing | null> {
  return request<AgentStoreListing | null>(
    "GET",
    `/agents/${encodeURIComponent(agentId)}/store`,
    undefined,
    options,
  );
}

/** Publish or refresh one Agent Store listing. */
export function publishAgentStoreListing(
  agentId: string,
  input: { category: AgentStoreCategory; tags: string[] },
  options: ApiOptions = {},
): Promise<AgentStoreListing> {
  return request<AgentStoreListing>(
    "PUT",
    `/agents/${encodeURIComponent(agentId)}/store`,
    input,
    options,
  );
}

/** Remove one Agent from the public catalog. */
export function unpublishAgentStoreListing(
  agentId: string,
  options: ApiOptions = {},
): Promise<AgentStoreListing> {
  return request<AgentStoreListing>(
    "DELETE",
    `/agents/${encodeURIComponent(agentId)}/store`,
    undefined,
    options,
  );
}

/** Install a published Agent Store listing into the active space. */
export function installAgentStoreListing(
  listingId: string,
  options: ApiOptions = {},
): Promise<Agent> {
  return request<Agent>(
    "POST",
    `/agent-store/${encodeURIComponent(listingId)}/install`,
    {},
    options,
  );
}

export function updateAgentStoreInstallation(
  listingId: string,
  options: ApiOptions = {},
): Promise<Agent> {
  return request<Agent>(
    "POST",
    `/agent-store/${encodeURIComponent(listingId)}/update`,
    {},
    options,
  );
}

export function previewAgentStoreInstallationUpdate(
  listingId: string,
  options: ApiOptions = {},
): Promise<AgentUpdatePreview> {
  return request<AgentUpdatePreview>(
    "GET",
    `/agent-store/${encodeURIComponent(listingId)}/update-preview`,
    undefined,
    options,
  );
}

export function saveAgentStoreUpdateCopy(
  listingId: string,
  options: ApiOptions = {},
): Promise<Agent> {
  return request<Agent>(
    "POST",
    `/agent-store/${encodeURIComponent(listingId)}/update-copy`,
    {},
    options,
  );
}

/** Add one listing to the caller's personal favorites. */
export function favoriteAgentStoreListing(
  listingId: string,
  options: ApiOptions = {},
): Promise<{ favorited: boolean }> {
  return request<{ favorited: boolean }>(
    "PUT",
    `/agent-store/${encodeURIComponent(listingId)}/favorite`,
    {},
    options,
  );
}

/** Remove one listing from the caller's personal favorites. */
export function unfavoriteAgentStoreListing(
  listingId: string,
  options: ApiOptions = {},
): Promise<{ favorited: boolean }> {
  return request<{ favorited: boolean }>(
    "DELETE",
    `/agent-store/${encodeURIComponent(listingId)}/favorite`,
    undefined,
    options,
  );
}

/** Load daily creator analytics for one published Agent. */
export function getAgentStoreAnalytics(
  agentId: string,
  days = 30,
  options: ApiOptions = {},
): Promise<AgentStoreAnalytics> {
  return request<AgentStoreAnalytics>(
    "GET",
    `/agents/${encodeURIComponent(agentId)}/store/analytics?days=${encodeURIComponent(String(days))}`,
    undefined,
    options,
  );
}

/** List the caller's saved prompts in the active space. */
export function listPrompts(options: ApiOptions = {}): Promise<PromptTemplate[]> {
  return request<PromptTemplate[]>("GET", "/prompts", undefined, options);
}

/** Save a prompt to the caller's prompt library. */
export function createPrompt(
  input: { title: string; body: string },
  options: ApiOptions = {},
): Promise<PromptTemplate> {
  return request<PromptTemplate>("POST", "/prompts", input, options);
}

/** Edit one saved prompt. */
export function updatePrompt(
  id: string,
  patch: { title?: string; body?: string },
  options: ApiOptions = {},
): Promise<PromptTemplate> {
  return request<PromptTemplate>(
    "PATCH",
    `/prompts/${encodeURIComponent(id)}`,
    definedFields(patch),
    options,
  );
}

/** Delete one saved prompt. */
export function deletePrompt(id: string, options: ApiOptions = {}): Promise<void> {
  return request<void>(
    "DELETE",
    `/prompts/${encodeURIComponent(id)}`,
    undefined,
    options,
  );
}

export interface SpeechClip {
  url: string;
  mime: string;
  model: string;
  voice: string;
}

/** Synthesize speech and return a playable media URL. */
export async function synthesizeSpeech(
  input: { text: string; voice?: string; format?: string; sessionId?: string | null },
  options: ApiOptions = {},
): Promise<SpeechClip> {
  const clip = await request<SpeechClip>(
    "POST",
    "/audio/speech",
    definedFields({
      input: input.text,
      voice: input.voice,
      format: input.format,
      session_id: input.sessionId ?? undefined,
    }),
    options,
  );
  const base = (options.baseUrl ?? apiBaseUrl()).replace(/\/+$/, "");
  return {
    ...clip,
    url: clip.url.startsWith("/media/") ? `${base}${clip.url}` : clip.url,
  };
}

export interface MediaItem {
  id: string;
  kind: "image" | "video" | "audio";
  mime: string;
  byte_size: number;
  session_id?: string | null;
  run_id?: string | null;
  created_at: string;
  url: string;
}

/** List generated media of the active space with fresh playable URLs. */
export async function listMedia(
  input: { sessionId?: string | null; limit?: number } = {},
  options: ApiOptions = {},
): Promise<MediaItem[]> {
  const base = (options.baseUrl ?? apiBaseUrl()).replace(/\/+$/, "");
  const rows = await request<MediaItem[]>(
    "GET",
    withQuery("/media", [
      ["session_id", input.sessionId ?? undefined],
      ["limit", input.limit],
    ]),
    undefined,
    options,
  );
  return rows.map((item) => ({
    ...item,
    url: item.url.startsWith("/media/") ? `${base}${item.url}` : item.url,
  }));
}
