import { API_BASE_URL } from "./config";
import { ApiError, readActiveSpace, readToken } from "./api";
import { parseCollabMessage } from "./collab-protocol";
import type {
  CollabParticipant,
  CollabServerMessage,
  CursorPosition,
} from "./collab-protocol";

export type { CollabParticipant, CursorPosition } from "./collab-protocol";

/** WebSocket URL of one artifact's collaboration room. */
export function artifactCollabUrl(
  artifactId: string,
  token: string,
  baseUrl: string = API_BASE_URL,
  spaceId: string | null = null,
): string {
  const base = baseUrl.replace(/\/+$/, "");
  const wsBase = base.replace(/^https:/i, "wss:").replace(/^http:/i, "ws:");
  const space = spaceId ? `&space=${encodeURIComponent(spaceId)}` : "";
  return `${wsBase}/artifacts/${encodeURIComponent(artifactId)}/collab?token=${encodeURIComponent(token)}${space}`;
}

export interface ArtifactCollabHandlers {
  onSync?: (message: Extract<CollabServerMessage, { type: "sync" }>) => void;
  onParticipants?: (participants: CollabParticipant[]) => void;
  onPresence?: (clientId: string, cursor: CursorPosition | null) => void;
  onUpdate?: (message: Extract<CollabServerMessage, { type: "update" }>) => void;
  onConflict?: (message: Extract<CollabServerMessage, { type: "conflict" }>) => void;
  onError?: (message: string, code?: string) => void;
  onClose?: (info: { code: number; reason: string; clean: boolean }) => void;
}

export interface ArtifactCollabOptions {
  /** Display name announced to collaborators. */
  name?: string;
  baseUrl?: string;
  /** Overrides the global WebSocket constructor (tests). */
  socketFactory?: (url: string) => WebSocket;
}

export interface ArtifactCollabConnection {
  url: string;
  clientId: () => string;
  sendHello: (name: string) => void;
  sendPresence: (cursor: CursorPosition | null) => void;
  sendEdit: (edit: {
    baseVersion: number;
    opId: string;
    title?: string;
    language?: string;
    content?: string;
  }) => void;
  close: () => void;
}

/** Opens the collaborative WebSocket for one artifact. */
export async function openArtifactCollab(
  artifactId: string,
  handlers: ArtifactCollabHandlers,
  options: ArtifactCollabOptions = {},
): Promise<ArtifactCollabConnection> {
  const token = await readToken();
  if (!token) {
    throw new ApiError("未登录：未找到访问令牌", 0, "ERR_NO_TOKEN");
  }
  const url = artifactCollabUrl(
    artifactId,
    token,
    options.baseUrl ?? API_BASE_URL,
    await readActiveSpace(),
  );
  const factory = options.socketFactory ?? ((target: string) => new WebSocket(target));
  const socket = factory(url);
  let clientId = "";
  const send = (frame: unknown): void => {
    if (socket.readyState === 1) socket.send(JSON.stringify(frame));
  };
  socket.onopen = () => {
    if (options.name) send({ type: "hello", name: options.name });
  };
  socket.onmessage = (event) => {
    if (typeof event.data !== "string") return;
    const message = parseCollabMessage(event.data);
    if (!message) return;
    switch (message.type) {
      case "sync":
        clientId = message.client_id;
        handlers.onSync?.(message);
        break;
      case "participants":
        handlers.onParticipants?.(message.participants ?? []);
        break;
      case "presence":
        handlers.onPresence?.(message.client_id, message.cursor ?? null);
        break;
      case "update":
        handlers.onUpdate?.(message);
        break;
      case "conflict":
        handlers.onConflict?.(message);
        break;
      case "error":
        handlers.onError?.(message.message, message.code);
        break;
      default:
        break;
    }
  };
  socket.onerror = () => handlers.onError?.("协作连接失败");
  socket.onclose = (event) =>
    handlers.onClose?.({
      code: event.code,
      reason: event.reason,
      clean: event.wasClean,
    });
  return {
    url,
    clientId: () => clientId,
    sendHello: (name) => send({ type: "hello", name }),
    sendPresence: (cursor) => send({ type: "presence", cursor }),
    sendEdit: (edit) =>
      send({
        type: "edit",
        base_version: edit.baseVersion,
        op_id: edit.opId,
        title: edit.title,
        language: edit.language,
        content: edit.content,
      }),
    close: () => {
      try {
        socket.close();
      } catch {
        // Already closed.
      }
    },
  };
}
