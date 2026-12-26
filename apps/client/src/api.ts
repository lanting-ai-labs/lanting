import { Storage } from "nsh";

import { API_BASE_URL, TOKEN_STORAGE_KEY } from "./config";
import type { FetchLike } from "./sse";

export interface ApiOptions {
  signal?: AbortSignal;
  baseUrl?: string;
  fetchImpl?: FetchLike;
}

export interface Session {
  id: string;
  title?: string | null;
  pinned?: boolean;
  archived?: boolean;
  project_id?: string | null;
  created_at?: string;
  updated_at?: string;
}

export interface Project {
  id: string;
  name: string;
  instructions?: string;
  default_model?: string | null;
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
}

export interface UsageSummary {
  input_tokens: number;
  output_tokens: number;
  runs: number;
}

export interface Credential {
  id: string;
  provider: string;
  label?: string;
  created_at?: string;
}

export interface Run {
  id: string;
  session_id?: string;
  status?: string;
  created_at?: string;
}

export type DocumentStatus = "pending" | "indexing" | "ready" | "failed";

export interface Collection {
  id: string;
  name: string;
  created_at?: string;
}

export interface Document {
  id: string;
  collection_id?: string | null;
  name: string;
  mime: string;
  byte_size: number;
  status: DocumentStatus;
  error?: string | null;
  created_at?: string;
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

export interface ListSessionsOptions extends ApiOptions {
  projectId?: string | null;
  archived?: boolean;
}

export interface CreateSessionOptions extends ApiOptions {
  projectId?: string | null;
}

export interface SearchSessionsOptions extends ApiOptions {
  projectId?: string | null;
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
}

export interface UpdateProjectInput {
  name?: string;
  instructions?: string;
  /** `null` clears the default model; omitted leaves it alone. */
  default_model?: string | null;
}

export interface CreateCredentialInput {
  provider: string;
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
}

export interface ListDocumentsOptions extends ApiOptions {
  /** Narrows the listing to one collection. */
  collectionId?: string | null;
}

export interface CreateDocumentInput {
  /** Collection the document is filed into; omitted leaves it unfiled. */
  collection_id?: string | null;
  name: string;
  /** One of `text/plain`, `text/markdown` or `text/html`. */
  mime: string;
  content: string;
}

export interface SearchKnowledgeOptions extends ApiOptions {
  /** Narrows the search to one collection. */
  collectionId?: string | null;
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

/** Read the bearer token from `Storage` (key `auth.token`). */
export function readToken(): Promise<string | null> {
  return Storage.getItem(TOKEN_STORAGE_KEY);
}

/** Store the bearer token in `Storage`. */
export function writeToken(token: string): Promise<void> {
  return Storage.setItem(TOKEN_STORAGE_KEY, token);
}

/** Remove the bearer token from `Storage`. */
export function clearToken(): Promise<void> {
  return Storage.removeItem(TOKEN_STORAGE_KEY);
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
  const token = await readToken();
  if (!token) {
    throw new ApiError("未登录：Storage 中没有 auth.token", 0, "ERR_NO_TOKEN");
  }
  const headers: Record<string, string> = {
    Accept: "application/json",
    Authorization: `Bearer ${token}`,
  };
  let payload: string | undefined;
  if (body !== undefined) {
    headers["Content-Type"] = "application/json";
    payload = JSON.stringify(body);
  }
  const base = (options.baseUrl ?? API_BASE_URL).replace(/\/+$/, "");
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

/** Drop keys whose value is `undefined`, keeping an explicit `null`. */
function definedFields(input: Record<string, unknown>): Record<string, unknown> {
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

/** Create a session (`POST /sessions`). */
export function createSession(
  title?: string,
  options: CreateSessionOptions = {},
): Promise<Session> {
  const body = definedFields({
    title: title && title.length > 0 ? title : undefined,
    project_id: options.projectId ?? undefined,
  });
  return request<Session>("POST", "/sessions", body, options);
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

/** Delete a session (`DELETE /sessions/{id}`). */
export function deleteSession(sessionId: string, options: ApiOptions = {}): Promise<void> {
  return request<void>(
    "DELETE",
    `/sessions/${encodeURIComponent(sessionId)}`,
    undefined,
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

/** List the model catalogue (`GET /models`). */
export async function listModels(options: ApiOptions = {}): Promise<ModelInfo[]> {
  const data = await request<ModelInfo[] | { models?: ModelInfo[] }>(
    "GET",
    "/models",
    undefined,
    options,
  );
  if (Array.isArray(data)) return data;
  return data?.models ?? [];
}

/** Read the token usage summary (`GET /usage?from=&to=`). */
export function getUsage(options: UsageOptions = {}): Promise<UsageSummary> {
  const path = withQuery("/usage", [
    ["from", options.from],
    ["to", options.to],
  ]);
  return request<UsageSummary>("GET", path, undefined, options);
}

/** Store a BYOK credential (`POST /credentials`). */
export function createCredential(
  input: CreateCredentialInput,
  options: ApiOptions = {},
): Promise<Credential> {
  const body = definedFields({
    provider: input.provider,
    label: input.label,
    api_key: input.api_key,
  });
  return request<Credential>("POST", "/credentials", body, options);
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

/** Start a run in a session (`POST /sessions/{sessionId}/runs`). */
export function createRun(
  sessionId: string,
  text: string,
  options: ApiOptions = {},
): Promise<Run> {
  return request<Run>(
    "POST",
    `/sessions/${encodeURIComponent(sessionId)}/runs`,
    { input: { type: "text", text } },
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

/** List the user's collections (`GET /collections`). */
export async function listCollections(options: ApiOptions = {}): Promise<Collection[]> {
  const data = await request<Collection[] | { collections?: Collection[] }>(
    "GET",
    "/collections",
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
  return request<Collection>("POST", "/collections", { name: input.name }, options);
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
  const path = withQuery("/documents", [["collection_id", options.collectionId ?? undefined]]);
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
  });
  return request<Document>("POST", "/documents", body, options);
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

/** Hybrid knowledge search (`GET /knowledge/search?q=&collection_id=&top_k=`). */
export async function searchKnowledge(
  query: string,
  options: SearchKnowledgeOptions = {},
): Promise<SearchHit[]> {
  const path = withQuery("/knowledge/search", [
    ["q", query],
    ["collection_id", options.collectionId ?? undefined],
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
