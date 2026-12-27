import type { Message } from "./api";
import { API_BASE_URL } from "./config";
import { formatDetail } from "./format";
import type { ChatAttachment, ChatMessage } from "./format";

/** Token-scoped generated media lives on the gateway and is stored as a path. */
function resolveMediaUrl(url: string): string {
  if (url.startsWith("/media/")) {
    return `${API_BASE_URL.replace(/\/+$/, "")}${url}`;
  }
  return url;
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
              type: "text",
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
          out.push({
            id: `${message.id}:result:${part.id}:${chunk++}`,
            role: "tool",
            text: "",
            streaming: false,
            messageId: message.id,
            runId: message.run_id,
            title: `tool.result · ${part.id}${part.is_error ? " · 失败" : ""}`,
            detail: part.content,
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
