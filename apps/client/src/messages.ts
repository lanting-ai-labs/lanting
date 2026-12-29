import type { Message } from "./api";
import { API_BASE_URL } from "./config";
import { formatDetail } from "./format";
import type { ChatAppData, ChatAttachment, ChatMessage, ChatSource } from "./format";

function parseToolApp(content: string): { detail: string; app?: ChatAppData } {
  try {
    const value = JSON.parse(content) as Record<string, unknown>;
    if (
      value &&
      typeof value === "object" &&
      (value.structuredContent !== undefined || Array.isArray(value.resources))
    ) {
      const resources = Array.isArray(value.resources)
        ? value.resources
            .filter(
              (item): item is Record<string, unknown> =>
                Boolean(item) && typeof item === "object" && typeof (item as { uri?: unknown }).uri === "string",
            )
            .map((item) => ({
              uri: String(item.uri),
              name: typeof item.name === "string" ? item.name : String(item.uri),
              description:
                typeof item.description === "string" ? item.description : undefined,
              mimeType: typeof item.mimeType === "string" ? item.mimeType : undefined,
            }))
        : [];
      const rawUi =
        value.ui && typeof value.ui === "object"
          ? (value.ui as Record<string, unknown>)
          : null;
      const approvalPolicy: "auto" | "ask" | "deny" =
        rawUi?.approvalPolicy === "auto" ||
        rawUi?.approvalPolicy === "deny"
          ? rawUi.approvalPolicy
          : "ask";
      const ui =
        rawUi &&
        typeof rawUi.resourceUri === "string" &&
        typeof rawUi.mimeType === "string" &&
        typeof rawUi.html === "string"
          ? {
              resourceUri: rawUi.resourceUri,
              mimeType: rawUi.mimeType,
              html: rawUi.html,
              approvalPolicy,
              toolInput: rawUi.toolInput,
              toolResult: rawUi.toolResult,
            }
          : undefined;
      return {
        detail: typeof value.text === "string" ? value.text : content,
        app: {
          structured: value.structuredContent,
          resources,
          ui,
        },
      };
    }
  } catch {
    // Plain text tool results stay as-is.
  }
  return { detail: content };
}

/** Token-scoped generated media lives on the gateway and is stored as a path. */
function resolveMediaUrl(url: string): string {
  if (url.startsWith("/media/")) {
    return `${API_BASE_URL.replace(/\/+$/, "")}${url}`;
  }
  return url;
}

function fileIdFromUrl(url: string): string | undefined {
  const match = /^\/files\/([^/?#]+)(?:[?#].*)?$/.exec(url.trim());
  return match?.[1];
}

/** Convert persisted message parts into the client's chat transcript rows. */
export function storedMessagesToChat(messages: Message[]): ChatMessage[] {
  const out: ChatMessage[] = [];

  for (const message of messages) {
    if (message.role === "system") continue;
    const role: ChatMessage["role"] =
      message.role === "user" ? "user" : message.role === "assistant" ? "assistant" : "tool";
    if (role === "user") {
      let text = "";
      const attachments: ChatAttachment[] = [];
      for (const part of message.parts) {
        switch (part.type) {
          case "text":
            text += part.text;
            break;
          case "attachment":
            attachments.push({
              type: part.mime.startsWith("video/") ? "video" : "text",
              name: part.name,
              mime: part.mime,
              text: part.text,
            });
            break;
          case "image":
            attachments.push({
              type: "image",
              name: "图片",
              mime: "image/*",
              url: part.url,
            });
            break;
          case "file":
            attachments.push({
              type: "text",
              name: part.name,
              mime: part.mime,
              url: part.url,
            });
            break;
        }
      }
      out.push({
        id: `${message.id}:user`,
        role: "user",
        text,
        streaming: false,
        messageId: message.id,
        runId: message.run_id,
        attachments,
      });
      continue;
    }
    let text = "";
    let chunk = 0;
    const callNames = new Map<string, string>();

    const flushText = (): void => {
      if (!text) return;
      if (role === "tool") {
        out.push({
          id: `${message.id}:text:${chunk++}`,
          role: "tool",
          text: "",
          streaming: false,
          messageId: message.id,
          runId: message.run_id,
          title: "tool",
          detail: text,
          collapsed: true,
        });
      } else {
        out.push({
          id: `${message.id}:text:${chunk++}`,
          role,
          text,
          streaming: false,
          messageId: message.id,
          runId: message.run_id,
        });
      }
      text = "";
    };

    for (const part of message.parts) {
      switch (part.type) {
        case "text":
          text += part.text;
          break;
        case "reasoning":
          flushText();
          out.push({
            id: `${message.id}:reasoning:${chunk++}`,
            role: "tool",
            text: "",
            streaming: false,
            messageId: message.id,
            runId: message.run_id,
            title: "reasoning",
            detail: part.text,
            collapsed: true,
          });
          break;
        case "tool_call":
          callNames.set(part.id, part.name);
          flushText();
          out.push({
            id: `${message.id}:call:${part.id}:${chunk++}`,
            role: "tool",
            text: "",
            streaming: false,
            messageId: message.id,
            runId: message.run_id,
            title: `tool.call ${part.name} · ${part.id}`,
            detail: formatDetail(part.args),
            collapsed: true,
          });
          break;
        case "tool_result":
          flushText();
          {
            const sources = extractSources(callNames.get(part.id), part.content);
            if (sources.length > 0) {
              out.push({
                id: `${message.id}:sources:${part.id}:${chunk++}`,
                role: "tool",
                text: "",
                streaming: false,
                messageId: message.id,
                runId: message.run_id,
                title: `sources · ${callNames.get(part.id) ?? "web"}`,
                detail: part.content,
                collapsed: true,
                sources,
              });
              break;
            }
          }
          const parsed = parseToolApp(part.content);
          out.push({
            id: `${message.id}:result:${part.id}:${chunk++}`,
            role: "tool",
            text: "",
            streaming: false,
            messageId: message.id,
            runId: message.run_id,
            title: `tool.result · ${part.id}${part.is_error ? " · 失败" : ""}`,
            detail: parsed.detail,
            app: parsed.app,
            collapsed: true,
          });
          break;
        case "image":
          flushText();
          if (role === "assistant") {
            out.push({
              id: `${message.id}:image:${chunk++}`,
              role: "assistant",
              text: "",
              streaming: false,
              messageId: message.id,
              runId: message.run_id,
              attachments: [
                {
                  type: "image",
                  name: "Generated image",
                  mime: "image/png",
                  url: part.url,
                },
              ],
            });
          } else {
            out.push({
              id: `${message.id}:image:${chunk++}`,
              role: "tool",
              text: "",
              streaming: false,
              messageId: message.id,
              runId: message.run_id,
              title: "image",
              detail: part.url,
              collapsed: true,
            });
          }
          break;
        case "video":
          flushText();
          if (role === "assistant") {
            out.push({
              id: `${message.id}:video:${chunk++}`,
              role: "assistant",
              text: "",
              streaming: false,
              messageId: message.id,
              runId: message.run_id,
              attachments: [
                {
                  type: "video",
                  name: "Generated video",
                  mime: "video/mp4",
                  url: resolveMediaUrl(part.url),
                },
              ],
            });
          } else {
            out.push({
              id: `${message.id}:video:${chunk++}`,
              role: "tool",
              text: "",
              streaming: false,
              messageId: message.id,
              runId: message.run_id,
              title: "video",
              detail: part.url,
              collapsed: true,
            });
          }
          break;
        case "file":
          flushText();
          if (role === "assistant") {
            const fileId = fileIdFromUrl(part.url);
            out.push({
              id: `${message.id}:file:${chunk++}`,
              role: "assistant",
              text: "",
              streaming: false,
              messageId: message.id,
              runId: message.run_id,
              attachments: [
                {
                  type: "file",
                  name: part.name,
                  mime: part.mime,
                  ...(fileId ? { fileId } : {}),
                },
              ],
            });
          } else {
            out.push({
              id: `${message.id}:file:${chunk++}`,
              role: "tool",
              text: "",
              streaming: false,
              messageId: message.id,
              runId: message.run_id,
              title: `file · ${part.name}`,
              detail: `${part.mime} · ${part.url}`,
              collapsed: true,
            });
          }
          break;
        case "attachment":
          flushText();
          out.push({
            id: `${message.id}:attachment:${chunk++}`,
            role: "tool",
            text: "",
            streaming: false,
            messageId: message.id,
            runId: message.run_id,
            title: `attachment · ${part.name}`,
            detail: `${part.mime}\n\n${part.text}`,
            collapsed: true,
          });
          break;
      }
    }
    flushText();
  }

  return out;
}

/** Extracts clickable web sources from `web_search` and `deep_research` JSON. */
export function extractSources(
  toolName: string | undefined,
  content: string,
): ChatSource[] {
  if (toolName !== "web_search" && toolName !== "deep_research") return [];
  let parsed: unknown;
  try {
    parsed = JSON.parse(content);
  } catch {
    return [];
  }
  const raw =
    toolName === "web_search"
      ? Array.isArray(parsed)
        ? parsed
        : []
      : parsed && typeof parsed === "object"
        ? ((parsed as { sources?: unknown }).sources as unknown[])
        : [];
  if (!Array.isArray(raw)) return [];
  const out: ChatSource[] = [];
  for (const item of raw) {
    if (!item || typeof item !== "object") continue;
    const record = item as Record<string, unknown>;
    const url = typeof record.url === "string" ? record.url.trim() : "";
    if (!url) continue;
    const title =
      typeof record.title === "string" && record.title.trim()
        ? record.title.trim()
        : url;
    const snippet =
      typeof record.snippet === "string"
        ? record.snippet
        : typeof record.excerpt === "string"
          ? record.excerpt
          : undefined;
    out.push({
      id: typeof record.id === "number" ? record.id : undefined,
      title,
      url,
      snippet,
      fetched: typeof record.fetched === "boolean" ? record.fetched : undefined,
    });
  }
  return out;
}
