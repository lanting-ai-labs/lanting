import type { Message } from "./api";
import { formatDetail } from "./format";
import type { ChatMessage } from "./format";

/** Convert persisted message parts into the client's chat transcript rows. */
export function storedMessagesToChat(messages: Message[]): ChatMessage[] {
  const out: ChatMessage[] = [];

  for (const message of messages) {
    if (message.role === "system") continue;
    const role: ChatMessage["role"] =
      message.role === "user" ? "user" : message.role === "assistant" ? "assistant" : "tool";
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
            title: `tool.result · ${part.id}${part.is_error ? " · 失败" : ""}`,
            detail: part.content,
            collapsed: true,
          });
          break;
        case "image":
          flushText();
          out.push({
            id: `${message.id}:image:${chunk++}`,
            role: "tool",
            text: "",
            streaming: false,
            title: "image",
            detail: part.url,
            collapsed: true,
          });
          break;
        case "file":
          flushText();
          out.push({
            id: `${message.id}:file:${chunk++}`,
            role: "tool",
            text: "",
            streaming: false,
            title: `file · ${part.name}`,
            detail: `${part.mime} · ${part.url}`,
            collapsed: true,
          });
          break;
      }
    }
    flushText();
  }

  return out;
}
