/**
 * Frames of the `computerd` terminal protocol, tunneled over the
 * `GET /computers/{id}/terminal` WebSocket. Every frame is a JSON text frame
 * with a `type`; byte fields (`stdin` / `stdout`) are base64.
 */
export interface StdinFrame {
  type: "stdin";
  data: string;
}

export interface StdoutFrame {
  type: "stdout";
  data: string;
}

export interface ResizeFrame {
  type: "resize";
  cols: number;
  rows: number;
}

export interface ExitFrame {
  type: "exit";
  code?: number | null;
  signal?: string | null;
}

export type TerminalFrame = StdinFrame | StdoutFrame | ResizeFrame | ExitFrame;

/** Base64-encode raw bytes (UTF-8 text is encoded with `TextEncoder` first). */
export function encodeBase64(bytes: Uint8Array): string {
  let binary = "";
  const chunk = 0x8000;
  for (let offset = 0; offset < bytes.length; offset += chunk) {
    const slice = bytes.subarray(offset, offset + chunk);
    binary += String.fromCharCode(...slice);
  }
  return btoa(binary);
}

/** Decode a base64 payload back to raw bytes. */
export function decodeBase64(data: string): Uint8Array {
  const binary = atob(data);
  const bytes = new Uint8Array(binary.length);
  for (let index = 0; index < binary.length; index += 1) {
    bytes[index] = binary.charCodeAt(index);
  }
  return bytes;
}

/** Encode typed text as a `stdin` frame (UTF-8 bytes, base64). */
export function encodeStdinFrame(text: string): StdinFrame {
  return { type: "stdin", data: encodeBase64(new TextEncoder().encode(text)) };
}

/** Encode a terminal size change as a `resize` frame. */
export function encodeResizeFrame(cols: number, rows: number): ResizeFrame {
  return {
    type: "resize",
    cols: Math.max(1, Math.round(cols)),
    rows: Math.max(1, Math.round(rows)),
  };
}

/** Serialize a frame for `WebSocket.send`. */
export function encodeTerminalFrame(frame: TerminalFrame): string {
  return JSON.stringify(frame);
}

/** Decode the UTF-8 text of a base64 `stdout` payload. */
export function decodeStdoutText(data: string): string {
  return new TextDecoder().decode(decodeBase64(data));
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return value !== null && typeof value === "object" && !Array.isArray(value);
}

/** Parse one incoming JSON frame; unknown or malformed frames return `null`. */
export function decodeTerminalFrame(raw: string): TerminalFrame | null {
  let parsed: unknown;
  try {
    parsed = JSON.parse(raw);
  } catch {
    return null;
  }
  if (!isRecord(parsed)) return null;
  const type = parsed.type;
  if (type === "stdin" || type === "stdout") {
    if (typeof parsed.data !== "string") return null;
    return { type, data: parsed.data };
  }
  if (type === "resize") {
    const cols = parsed.cols;
    const rows = parsed.rows;
    if (
      typeof cols !== "number" ||
      typeof rows !== "number" ||
      !Number.isFinite(cols) ||
      !Number.isFinite(rows)
    ) {
      return null;
    }
    return { type: "resize", cols, rows };
  }
  if (type === "exit") {
    const code = parsed.code;
    const signal = parsed.signal;
    return {
      type: "exit",
      code: typeof code === "number" ? code : null,
      signal: typeof signal === "string" ? signal : null,
    };
  }
  return null;
}
