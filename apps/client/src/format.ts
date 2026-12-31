/** A message row in the chat transcript. */
export interface ChatAttachment {
  type: "text" | "image" | "document" | "video" | "audio" | "file";
  name: string;
  mime: string;
  fileId?: string;
  text?: string;
  url?: string;
  dataBase64?: string;
}

export interface ChatMessage {
  id: string;
  role: "user" | "assistant" | "tool";
  text: string;
  streaming: boolean;
  messageId?: string;
  runId?: string | null;
  /** Display name of the user who authored a group-chat message. */
  authorName?: string;
  attachments?: ChatAttachment[];
  /** Web sources extracted from `web_search` / `deep_research` tool results. */
  sources?: ChatSource[];
  title?: string;
  detail?: string;
  collapsed?: boolean;
  /** Structured MCP app data attached to a tool result. */
  app?: ChatAppData;
  /** Stable tool-call identifier used to pair calls and results. */
  toolCallId?: string;
  /** Tool name reported by the model or persisted message. */
  toolName?: string;
  /** Short command/query/path summary shown in a compact step row. */
  toolSummary?: string;
  /** Formatted tool input. */
  toolInput?: string;
  /** Formatted tool output. */
  toolOutput?: string;
  /** Whether the paired tool call failed. */
  toolError?: boolean;
  /** Current tool lifecycle status. */
  toolStatus?: "pending" | "running" | "success" | "error" | "approval";
  /** Consecutive execution steps grouped into one transcript row. */
  toolGroup?: ChatMessage[];
}

export interface McpResourceLink {
  uri: string;
  name: string;
  description?: string;
  mimeType?: string;
}

export interface ChatAppData {
  structured?: unknown;
  resources?: McpResourceLink[];
  ui?: {
    resourceUri: string;
    mimeType: string;
    html: string;
    approvalPolicy?: "auto" | "ask" | "deny";
    toolInput?: unknown;
    toolResult?: unknown;
  };
}

/** One web source cited by a search or deep-research tool result. */
export interface ChatSource {
  id?: number;
  title: string;
  url: string;
  snippet?: string;
  fetched?: boolean;
}

/** Turn any thrown value into the message the error bar shows. */
export function describeError(error: unknown): string {
  if (error !== null && typeof error === "object") {
    const e = error as { code?: string; message?: string; status?: number };
    if (e.code === "ERR_ACCESS_DENIED") {
      return `网络请求被 capabilities 白名单拒绝（ERR_ACCESS_DENIED）：${e.message ?? ""}`;
    }
    if (e.status === 429) {
      const code = e.code ?? "too_many_requests";
      return `配额已用完（${code}）：${e.message ?? "请求过于频繁"}`;
    }
    if (e.status === 400) {
      const code = e.code ?? "bad_request";
      return `请求无效（${code}）：${e.message ?? ""}`;
    }
    if (e.status === 409) {
      const code = e.code ?? "conflict";
      if (code === "computer_quota_exceeded") {
        return `云电脑配额已用尽（${code}）：${e.message ?? ""}`;
      }
      return `请求冲突（${code}）：${e.message ?? ""}`;
    }
    if (e.status === 401) return `未认证（401）：${e.message ?? ""}`;
    if (e.status === 403) return `无权限（403）：${e.message ?? ""}`;
    if (e.status === 404) return `资源不存在（404）：${e.message ?? ""}`;
    if (e.status === 503 && e.code === "byok_disabled") {
      return `BYOK 未开启（byok_disabled）：${e.message ?? ""}`;
    }
    if (e.message) return e.message;
    if (e.code) return e.code;
  }
  return String(error);
}

/** Pretty-print a tool argument or result. */
export function formatDetail(value: unknown): string {
  if (typeof value === "string") return value;
  try {
    return JSON.stringify(value, null, 2) ?? String(value);
  } catch {
    return String(value);
  }
}

/** Stable sort with pinned sessions first, keeping the server order otherwise. */
export function sortSessions<T extends { pinned?: boolean | null }>(list: readonly T[]): T[] {
  return [...list].sort((a, b) => Number(Boolean(b.pinned)) - Number(Boolean(a.pinned)));
}

/** The unique key of a model in the picker (`provider:id`). */
export function modelKey(model: {
  provider: string;
  id: string;
  selector?: string | null;
}): string {
  return model.selector ?? `${model.provider}:${model.id}`;
}

/** Human readable byte size (`17 B`, `2.0 KB`). */
export function formatBytes(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes < 0) return "—";
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
}

/** Retrieval score with two decimals (`0.50`). */
export function formatScore(score: number): string {
  return Number.isFinite(score) ? score.toFixed(2) : "—";
}

/** Truncate a snippet for display, keeping the head and marking the cut. */
export function truncateText(text: string, max = 160): string {
  const flat = text.replace(/\s+/g, " ").trim();
  return flat.length > max ? `${flat.slice(0, max)}…` : flat;
}
