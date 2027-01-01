import type { ChatMessage } from "./format";

export interface SessionChangedFile {
  path: string;
  action: "write" | "create" | "update";
  source: string;
  failed: boolean;
}

function flattenToolMessages(messages: readonly ChatMessage[]): ChatMessage[] {
  const rows: ChatMessage[] = [];
  const visit = (message: ChatMessage): void => {
    if (message.toolGroup?.length) {
      for (const grouped of message.toolGroup) visit(grouped);
      return;
    }
    rows.push(message);
  };
  for (const message of messages) visit(message);
  return rows;
}

function toolArguments(message: ChatMessage): Record<string, unknown> | null {
  const raw = message.toolInput?.trim();
  if (!raw) return null;
  try {
    const parsed = JSON.parse(raw) as unknown;
    return parsed && typeof parsed === "object" && !Array.isArray(parsed)
      ? (parsed as Record<string, unknown>)
      : null;
  } catch {
    return null;
  }
}

function materializedPaths(message: ChatMessage): string[] {
  const output = message.toolOutput ?? "";
  const match = /materialized=\[([^\]]*)\]/.exec(output);
  if (!match) return [];
  return [...match[1].matchAll(/"([^"]+)"/g)].map((item) => item[1]);
}

/**
 * Extracts concrete file mutations from tool calls in a session. Repeated
 * writes to the same path keep only the latest result.
 */
export function changedFilesFromMessages(
  messages: readonly ChatMessage[],
): SessionChangedFile[] {
  const byPath = new Map<string, SessionChangedFile>();
  for (const message of flattenToolMessages(messages)) {
    const args = toolArguments(message);
    const tool = message.toolName ?? "";
    if (tool === "computer_fs") {
      const action = typeof args?.action === "string" ? args.action : "";
      const path = typeof args?.path === "string" ? args.path.trim() : "";
      if (action === "write" && path) {
        byPath.set(path, {
          path,
          action: "write",
          source: "文件工具",
          failed: Boolean(message.toolError),
        });
      }
    }
    if (tool === "skill_load") {
      for (const path of materializedPaths(message)) {
        byPath.set(path, {
          path,
          action: "create",
          source: "Skill",
          failed: Boolean(message.toolError),
        });
      }
    }
    if (tool === "github_write" && args) {
      const path =
        typeof args.path === "string"
          ? args.path
          : typeof args.file_path === "string"
            ? args.file_path
            : "";
      if (path) {
        byPath.set(path, {
          path,
          action: "update",
          source: "GitHub",
          failed: Boolean(message.toolError),
        });
      }
    }
  }
  return [...byPath.values()];
}

