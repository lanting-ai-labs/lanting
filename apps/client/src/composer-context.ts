export type ComposerContextKind = "agent" | "file" | "knowledge" | "mcp";

export interface ComposerContextMention {
  start: number;
  end: number;
  query: string;
}

export interface ComposerContextOption {
  id: string;
  kind: ComposerContextKind;
  name: string;
  subtitle?: string;
  keywords?: readonly string[];
  disabled?: boolean;
  disabledReason?: string;
  selected?: boolean;
  serverId?: string;
  connectionId?: string;
}

export interface ComposerContextGroup {
  kind: ComposerContextKind;
  label: string;
  options: ComposerContextOption[];
}

export interface DetectComposerContextOptions {
  groupChat?: boolean;
}

export interface ReplaceComposerContextResult {
  text: string;
  cursor: number;
}

export const COMPOSER_CONTEXT_KINDS: readonly ComposerContextKind[] = [
  "agent",
  "file",
  "knowledge",
  "mcp",
];

const KIND_LABELS: Record<ComposerContextKind, string> = {
  agent: "Agent",
  file: "文件",
  knowledge: "知识库",
  mcp: "MCP",
};

const KIND_ALIASES: Record<ComposerContextKind, readonly string[]> = {
  agent: ["agent", "agents", "助手", "智能体", "gpt"],
  file: ["file", "files", "文件", "文件库"],
  knowledge: ["knowledge", "kb", "知识", "知识库", "集合"],
  mcp: ["mcp", "connector", "connectors", "连接器", "账号"],
};

export function composerContextKindLabel(kind: ComposerContextKind): string {
  return KIND_LABELS[kind];
}

export function composerContextKindAliases(
  kind: ComposerContextKind,
): readonly string[] {
  return [kind, ...KIND_ALIASES[kind]];
}

function isAsciiAlphaNumeric(value: string): boolean {
  const code = value.charCodeAt(0);
  return (
    (code >= 48 && code <= 57) ||
    (code >= 65 && code <= 90) ||
    (code >= 97 && code <= 122)
  );
}

function hasMentionBoundary(text: string, atIndex: number): boolean {
  if (atIndex === 0) return true;
  const previous = text.charAt(atIndex - 1);
  if (/\s/.test(previous)) return true;
  // Unicode letters (including CJK) can precede a mention without a space.
  if (previous.charCodeAt(0) > 127) return true;
  if (isAsciiAlphaNumeric(previous)) return false;
  if (
    previous === "_" &&
    atIndex >= 2 &&
    isAsciiAlphaNumeric(text.charAt(atIndex - 2))
  ) {
    return false;
  }
  return true;
}

/**
 * Find the `@query` token immediately before the caret.
 *
 * `cursor` is a UTF-16 offset from NSH's Input selection event. When omitted,
 * the end of the text is used as a deterministic fallback.
 */
export function detectComposerContextMention(
  text: string,
  cursor?: number | null,
  options: DetectComposerContextOptions = {},
): ComposerContextMention | null {
  if (cursor !== undefined && cursor !== null && cursor < 0) return null;
  const end = Math.max(0, Math.min(cursor ?? text.length, text.length));
  if (end === 0) return null;

  let start = -1;
  for (let index = end - 1; index >= 0; index -= 1) {
    const character = text.charAt(index);
    if (character === "@") {
      start = index;
      break;
    }
    if (/\s/.test(character)) break;
  }
  if (start < 0 || !hasMentionBoundary(text, start)) return null;

  const query = text.slice(start + 1, end);
  if (query.includes("@")) return null;
  if (options.groupChat && query.toLowerCase().startsWith("chatgpt")) {
    return null;
  }
  return { start, end, query };
}

/** Remove the exact `@query` range and return the caret where it started. */
export function replaceComposerContextMention(
  text: string,
  mention: Pick<ComposerContextMention, "start" | "end">,
): ReplaceComposerContextResult {
  const start = Math.max(0, Math.min(mention.start, text.length));
  const end = Math.max(start, Math.min(mention.end, text.length));
  return {
    text: `${text.slice(0, start)}${text.slice(end)}`,
    cursor: start,
  };
}

function searchableText(option: ComposerContextOption): string {
  return [
    composerContextKindLabel(option.kind),
    ...composerContextKindAliases(option.kind),
    option.name,
    option.subtitle ?? "",
    ...(option.keywords ?? []),
  ]
    .join(" ")
    .toLowerCase();
}

function kindHint(
  query: string,
): { kind: ComposerContextKind; remainder: string } | null {
  for (const kind of COMPOSER_CONTEXT_KINDS) {
    const aliases = [...composerContextKindAliases(kind)].sort(
      (left, right) => right.length - left.length,
    );
    for (const alias of aliases) {
      if (alias.length < 2) continue;
      if (query === alias) return { kind, remainder: "" };
      if (query.startsWith(alias)) {
        return { kind, remainder: query.slice(alias.length) };
      }
    }
  }
  return null;
}

/** Filter candidates by a type alias (`知识`, `file`, ...) or name fragment. */
export function filterComposerContextOptions(
  options: readonly ComposerContextOption[],
  rawQuery: string,
): ComposerContextOption[] {
  const query = rawQuery.trim().toLowerCase();
  if (!query) return [...options];

  const hinted = kindHint(query);
  const tokens = (hinted ? hinted.remainder : query)
    .split(/\s+/)
    .filter(Boolean);

  return options.filter((option) => {
    if (hinted && option.kind !== hinted.kind) return false;
    if (tokens.length === 0) return true;
    const haystack = searchableText(option);
    return tokens.every((token) => haystack.includes(token));
  });
}

/** Group options in the fixed menu order: Agent, files, knowledge, MCP. */
export function groupComposerContextOptions(
  options: readonly ComposerContextOption[],
): ComposerContextGroup[] {
  return COMPOSER_CONTEXT_KINDS.flatMap((kind) => {
    const items = options.filter((option) => option.kind === kind);
    return items.length > 0
      ? [{ kind, label: composerContextKindLabel(kind), options: items }]
      : [];
  });
}

/** Keep non-empty IDs once, preserving their first-seen order. */
export function dedupeComposerContextIds(
  values: readonly string[],
): string[] {
  const seen = new Set<string>();
  const result: string[] = [];
  for (const raw of values) {
    const value = raw.trim();
    if (!value || seen.has(value)) continue;
    seen.add(value);
    result.push(value);
  }
  return result;
}

export function toggleComposerContextId(
  values: readonly string[],
  id: string,
): string[] {
  const normalized = dedupeComposerContextIds(values);
  return normalized.includes(id)
    ? normalized.filter((value) => value !== id)
    : [...normalized, id];
}
