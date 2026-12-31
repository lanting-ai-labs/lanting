import type { SessionTurn } from "./api";
import type { ChatMessage } from "./format";

export interface ConversationTurn {
  number: number;
  messageId: string;
  preview: string;
  local: boolean;
}

function userMessageId(message: ChatMessage): string {
  return message.messageId ?? message.id;
}

function previewForMessage(message: ChatMessage): string {
  const text = message.text.replace(/\s+/g, " ").trim();
  if (text) {
    return text.length > 80 ? `${text.slice(0, 79)}…` : text;
  }
  const attachment = message.attachments?.[0]?.name;
  return attachment || "附件消息";
}

/** Local user-message anchors in transcript order. */
export function localConversationTurns(
  messages: readonly ChatMessage[],
): Array<{ messageId: string; preview: string }> {
  return messages
    .filter((message) => message.role === "user")
    .map((message) => ({
      messageId: userMessageId(message),
      preview: previewForMessage(message),
    }));
}

/**
 * Combines server-indexed turns with newly appended local turns. Optimistic
 * messages use the final session ordinal until the server index catches up.
 */
export function mergeConversationTurns(
  indexed: readonly SessionTurn[],
  local: ReadonlyArray<{ messageId: string; preview: string }>,
  total: number,
): ConversationTurn[] {
  const byId = new Map<string, ConversationTurn>();
  for (const turn of indexed) {
    byId.set(turn.message_id, {
      number: turn.number,
      messageId: turn.message_id,
      preview: turn.preview || "附件消息",
      local: false,
    });
  }
  const known = local.map((turn) => byId.get(turn.messageId)?.number ?? null);
  for (let index = 0; index < local.length; index += 1) {
    const turn = local[index];
    if (known[index] !== null) continue;
    let number: number | null = null;
    for (let next = index + 1; next < local.length; next += 1) {
      if (known[next] !== null) {
        number = Math.max(1, known[next]! - (next - index));
        break;
      }
    }
    if (number === null) {
      for (let previous = index - 1; previous >= 0; previous -= 1) {
        if (known[previous] !== null) {
          number = known[previous]! + (index - previous);
          break;
        }
      }
    }
    if (number === null) {
      number = Math.max(1, total - (local.length - 1 - index));
    }
    known[index] = number;
    byId.set(turn.messageId, {
      number,
      messageId: turn.messageId,
      preview: turn.preview,
      local: true,
    });
  }
  return [...byId.values()].sort((left, right) => left.number - right.number);
}

/** Maps every raw transcript message to its user-authored turn, when present. */
export function turnNumbersByMessage(
  messages: readonly ChatMessage[],
  turns: ReadonlyArray<{ messageId: string; number: number }>,
): Map<string, number> {
  const numberById = new Map(turns.map((turn) => [turn.messageId, turn.number]));
  const result = new Map<string, number>();
  let current: number | null = null;
  for (const message of messages) {
    const messageId = message.messageId ?? message.id;
    if (message.role === "user") {
      current = numberById.get(messageId) ?? null;
    }
    if (current !== null) {
      result.set(message.id, current);
      if (message.messageId) result.set(message.messageId, current);
    }
  }
  return result;
}

/** Finds the turn represented by a row in the grouped display transcript. */
export function turnNumberForDisplayMessage(
  message: ChatMessage,
  turnByMessage: ReadonlyMap<string, number>,
): number | null {
  return (
    turnByMessage.get(message.id) ??
    (message.messageId ? turnByMessage.get(message.messageId) : undefined) ??
    null
  );
}
