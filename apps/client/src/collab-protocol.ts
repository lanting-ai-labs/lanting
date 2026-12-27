/** A participant in a collaborative artifact room. */
export interface CollabParticipant {
  client_id: string;
  user_id: string;
  name: string;
  color: string;
  cursor?: CursorPosition | null;
  can_write: boolean;
}

/** A caret position in the shared editor (0-based line and UTF-16 column). */
export interface CursorPosition {
  line: number;
  column: number;
}

/** The artifact shape carried by collaboration frames. */
export interface CollabArtifact {
  id: string;
  session_id: string;
  run_id?: string | null;
  message_id?: string | null;
  title: string;
  kind: "document" | "code";
  language: string;
  content: string;
  version: number;
  created_at?: string;
  updated_at?: string;
}

/** Frames sent by the gateway over the artifact collaboration socket. */
export type CollabServerMessage =
  | {
      type: "sync";
      client_id: string;
      artifact: CollabArtifact;
      participants: CollabParticipant[];
      can_write: boolean;
    }
  | { type: "participants"; participants: CollabParticipant[] }
  | { type: "presence"; client_id: string; cursor: CursorPosition | null }
  | {
      type: "update";
      artifact: CollabArtifact;
      author_client_id: string;
      op_id: string;
      overlapping: number;
    }
  | { type: "conflict"; artifact: CollabArtifact; message: string }
  | { type: "error"; code: string; message: string }
  | { type: "pong" };

/** Decodes one text frame, returning `null` for anything unrecognized. */
export function parseCollabMessage(raw: string): CollabServerMessage | null {
  let value: unknown;
  try {
    value = JSON.parse(raw);
  } catch {
    return null;
  }
  if (!value || typeof value !== "object") return null;
  const type = (value as { type?: unknown }).type;
  if (typeof type !== "string") return null;
  return value as CollabServerMessage;
}

/** A single replacement in a string, in UTF-16 code unit indices. */
export interface TextSplice {
  start: number;
  deleteCount: number;
  insert: string;
}

/** Computes the minimal single splice that turns `base` into `next`. */
export function diffSplice(base: string, next: string): TextSplice | null {
  if (base === next) return null;
  let start = 0;
  const minLength = Math.min(base.length, next.length);
  while (start < minLength && base.charCodeAt(start) === next.charCodeAt(start)) {
    start += 1;
  }
  let baseEnd = base.length;
  let nextEnd = next.length;
  while (
    baseEnd > start &&
    nextEnd > start &&
    base.charCodeAt(baseEnd - 1) === next.charCodeAt(nextEnd - 1)
  ) {
    baseEnd -= 1;
    nextEnd -= 1;
  }
  return {
    start,
    deleteCount: baseEnd - start,
    insert: next.slice(start, nextEnd),
  };
}

/** Applies a splice, clamping positions to the target text. */
export function applySplice(text: string, splice: TextSplice): string {
  const start = Math.max(0, Math.min(splice.start, text.length));
  const end = Math.max(start, Math.min(start + splice.deleteCount, text.length));
  return text.slice(0, start) + splice.insert + text.slice(end);
}

/** Re-applies local typing made after an edit was sent onto the merged ack. */
export function rebaseLocalEdit(sent: string, local: string, server: string): string {
  const splice = diffSplice(sent, local);
  if (!splice) return server;
  return applySplice(server, splice);
}

/** Updates one participant's cursor in a new list. */
export function withParticipantCursor(
  participants: CollabParticipant[],
  clientId: string,
  cursor: CursorPosition | null,
): CollabParticipant[] {
  return participants.map((participant) =>
    participant.client_id === clientId ? { ...participant, cursor } : participant,
  );
}

/** Short presence summary shown in the canvas header. */
export function presenceLabel(participants: CollabParticipant[]): string {
  if (participants.length === 0) return "实时协作未连接";
  const names = participants.map((participant) => participant.name).join("、");
  return `实时协作：在线 ${participants.length} 人（${names}）`;
}
