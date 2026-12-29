import { API_BASE_URL } from "./config";
import { getLockedChatUnlockToken } from "./api";

/** The shape of `fetch` the SSE client and the REST wrapper depend on. */
export type FetchLike = (input: string, init?: RequestInit) => Promise<Response>;

/** One Server-Sent Event as it came off the wire. */
export interface SseEvent {
  /** The `id:` field: the run's cursor, present when the server sent one. */
  id?: string;
  /** The `event:` field, `"message"` when the server sent none. */
  event: string;
  /** The `data:` lines joined with `\n`. */
  data: string;
}

/**
 * Incremental SSE parser: feed it decoded text or raw UTF-8 bytes with
 * `push`, and it returns the events completed by that chunk. It keeps the
 * last `id:` it saw as `cursor` so a reconnect can resume with `from_seq`.
 */
export class SseParser {
  private buffer = "";
  private eventType = "";
  private dataLines: string[] = [];
  private pendingId: string | undefined;
  private lastCursor: string;
  private decoder: TextDecoder | undefined;

  constructor(initialCursor = "") {
    this.lastCursor = initialCursor;
  }

  /** The last `id:` field received (or the initial cursor before any). */
  get cursor(): string {
    return this.lastCursor;
  }

  /** Feed one chunk and return the events it completed. */
  push(chunk: string | Uint8Array): SseEvent[] {
    const text = typeof chunk === "string" ? chunk : this.decode(chunk);
    this.buffer += text;
    const events: SseEvent[] = [];
    let newline = this.buffer.indexOf("\n");
    while (newline !== -1) {
      let line = this.buffer.slice(0, newline);
      this.buffer = this.buffer.slice(newline + 1);
      if (line.endsWith("\r")) line = line.slice(0, -1);
      this.processLine(line, events);
      newline = this.buffer.indexOf("\n");
    }
    return events;
  }

  /** Flush the byte decoder at end of stream; returns any events still formed. */
  end(): SseEvent[] {
    const events: SseEvent[] = [];
    if (this.decoder) {
      this.buffer += this.decoder.decode();
      this.decoder = undefined;
    }
    if (this.buffer.length > 0) {
      let line = this.buffer;
      this.buffer = "";
      if (line.endsWith("\r")) line = line.slice(0, -1);
      this.processLine(line, events);
    }
    return events;
  }

  private decode(chunk: Uint8Array): string {
    if (!this.decoder) this.decoder = new TextDecoder("utf-8");
    return this.decoder.decode(chunk, { stream: true });
  }

  private processLine(line: string, events: SseEvent[]): void {
    if (line === "") {
      this.dispatch(events);
      return;
    }
    // A line starting with `:` is a comment / keep-alive.
    if (line.startsWith(":")) return;
    const colon = line.indexOf(":");
    const field = colon === -1 ? line : line.slice(0, colon);
    let value = colon === -1 ? "" : line.slice(colon + 1);
    if (value.startsWith(" ")) value = value.slice(1);
    switch (field) {
      case "event":
        this.eventType = value;
        break;
      case "data":
        this.dataLines.push(value);
        break;
      case "id":
        if (!value.includes("\0")) {
          this.pendingId = value;
          this.lastCursor = value;
        }
        break;
      default:
        // `retry:` is a server hint; subscribeRun owns the backoff schedule.
        break;
    }
  }

  private dispatch(events: SseEvent[]): void {
    if (this.dataLines.length > 0) {
      const event: SseEvent = {
        event: this.eventType || "message",
        data: this.dataLines.join("\n"),
      };
      if (this.pendingId !== undefined) event.id = this.pendingId;
      events.push(event);
    }
    this.eventType = "";
    this.dataLines = [];
    this.pendingId = undefined;
  }
}

/** A run event after normalization: dot-named `type` plus its payload fields. */
export interface RunEvent {
  type: string;
  runId?: string;
  seq?: number;
  text?: string;
  id?: string;
  name?: string;
  args?: unknown;
  content?: string;
  isError?: boolean;
  code?: string;
  message?: string;
  messageId?: string;
  subrunRunId?: string;
  droppedMessages?: number;
  estimatedInputTokens?: number;
  availableInputTokens?: number;
  [key: string]: unknown;
}

/**
 * Turn a raw SSE event into a run event. Accepts both the dot-named wire
 * format (`{ "type": "message.delta", "text": "…" }`) and the Rust
 * `RunEvent` envelope (`{ "run_id": …, "seq": …, "kind": { "type": "message_delta", … } }`).
 */
export function normalizeRunEvent(raw: SseEvent): RunEvent {
  const eventName = raw.event && raw.event !== "message" ? raw.event : "";
  let parsed: Record<string, unknown> | undefined;
  if (raw.data.length > 0) {
    try {
      const value = JSON.parse(raw.data) as unknown;
      if (value !== null && typeof value === "object" && !Array.isArray(value)) {
        parsed = value as Record<string, unknown>;
      }
    } catch {
      parsed = undefined;
    }
  }
  if (!parsed) {
    return { type: eventName || "message", text: raw.data };
  }
  const kind =
    parsed.kind !== null && typeof parsed.kind === "object" && !Array.isArray(parsed.kind)
      ? (parsed.kind as Record<string, unknown>)
      : undefined;
  const parsedType = typeof parsed.type === "string" ? parsed.type : undefined;
  const kindType = kind && typeof kind.type === "string" ? kind.type : undefined;
  let type = parsedType ?? kindType ?? (eventName || "message");
  type = type.replace(/_/g, ".");
  if (type === "message" && eventName) type = eventName;

  const event: RunEvent = { ...(kind ?? {}), ...parsed, type };
  if (kind && typeof kind.run_id === "string") {
    event.subrunRunId = kind.run_id;
  }
  const fields = event as Record<string, unknown>;
  if (event.runId === undefined && typeof fields.run_id === "string") event.runId = fields.run_id;
  if (event.messageId === undefined && typeof fields.message_id === "string") {
    event.messageId = fields.message_id;
  }
  if (event.isError === undefined && typeof fields.is_error === "boolean") {
    event.isError = fields.is_error;
  }
  if (event.seq === undefined && raw.id !== undefined && /^\d+$/.test(raw.id)) {
    event.seq = Number(raw.id);
  }
  if (event.droppedMessages === undefined && typeof fields.dropped_messages === "number") {
    event.droppedMessages = fields.dropped_messages;
  }
  if (
    event.estimatedInputTokens === undefined &&
    typeof fields.estimated_input_tokens === "number"
  ) {
    event.estimatedInputTokens = fields.estimated_input_tokens;
  }
  if (
    event.availableInputTokens === undefined &&
    typeof fields.available_input_tokens === "number"
  ) {
    event.availableInputTokens = fields.available_input_tokens;
  }
  return event;
}

/**
 * Coalesces streamed deltas into one update per ~16 ms window so a fast
 * stream does not drive one UI write per token.
 */
export interface DeltaBufferOptions {
  intervalMs?: number;
  schedule?: (fn: () => void, delayMs: number) => unknown;
  cancel?: (handle: unknown) => void;
}

export class DeltaBuffer {
  private pending = "";
  private timer: unknown;
  private readonly intervalMs: number;
  private readonly schedule: (fn: () => void, delayMs: number) => unknown;
  private readonly cancel: (handle: unknown) => void;

  constructor(
    private readonly onFlush: (text: string) => void,
    options: DeltaBufferOptions = {},
  ) {
    this.intervalMs = options.intervalMs ?? 16;
    this.schedule = options.schedule ?? ((fn, delayMs) => setTimeout(fn, delayMs));
    this.cancel = options.cancel ?? ((handle) => clearTimeout(handle as number));
  }

  /** Add a delta; the first one schedules a flush for the current window. */
  push(delta: string): void {
    if (delta.length === 0) return;
    this.pending += delta;
    if (this.timer === undefined) {
      this.timer = this.schedule(() => {
        this.timer = undefined;
        this.flushPending();
      }, this.intervalMs);
    }
  }

  /** Emit everything buffered now and cancel the scheduled flush. */
  flush(): void {
    if (this.timer !== undefined) {
      this.cancel(this.timer);
      this.timer = undefined;
    }
    this.flushPending();
  }

  /** Drop everything buffered and cancel the scheduled flush. */
  clear(): void {
    if (this.timer !== undefined) {
      this.cancel(this.timer);
      this.timer = undefined;
    }
    this.pending = "";
  }

  private flushPending(): void {
    if (this.pending.length === 0) return;
    const text = this.pending;
    this.pending = "";
    this.onFlush(text);
  }
}

/** Build the events URL for a run, always carrying `from_seq`. */
export function runEventsUrl(
  runId: string,
  fromSeq: number | string = 0,
  baseUrl: string = API_BASE_URL,
): string {
  const base = baseUrl.replace(/\/+$/, "");
  return `${base}/runs/${encodeURIComponent(runId)}/events?from_seq=${encodeURIComponent(String(fromSeq))}`;
}

export interface SubscribeRunOptions {
  runId: string;
  /** Where to resume from; the first request sends `?from_seq=<fromSeq>`. */
  fromSeq?: number | string;
  onEvent: (event: RunEvent) => void;
  /** Aborting it cancels the request, the reader and any pending retry. */
  signal?: AbortSignal;
  /** Bearer token sent as `Authorization: Bearer <token>` when non-empty. */
  token?: string | null;
  /** Active workspace space sent as `X-Lanting-Space`. */
  spaceId?: string | null;
  baseUrl?: string;
  fetchImpl?: FetchLike;
  minRetryDelayMs?: number;
  maxRetryDelayMs?: number;
  /** Maximum reconnects after a stream ends; default unlimited. */
  maxRetries?: number;
  /** Injectable delay for tests; defaults to an abortable `setTimeout`. */
  sleep?: (ms: number, signal?: AbortSignal) => Promise<void>;
  onError?: (error: unknown) => void;
  onReconnect?: (info: { attempt: number; delayMs: number; fromSeq: string }) => void;
  /** Events that end the subscription instead of reconnecting. */
  isTerminal?: (event: RunEvent) => boolean;
}

export interface RunSubscription {
  /** Resolves when the subscription ends (terminal event, abort, or retry cap). */
  readonly done: Promise<void>;
  /** Cancel the stream and any scheduled reconnect. */
  close(): void;
}

function defaultIsTerminal(event: RunEvent): boolean {
  return event.type === "run.completed" || event.type === "run.error";
}

function defaultSleep(ms: number, signal?: AbortSignal): Promise<void> {
  return new Promise<void>((resolve) => {
    if (signal?.aborted) {
      resolve();
      return;
    }
    let timer: number | undefined;
    const finish = () => {
      if (timer !== undefined) {
        clearTimeout(timer);
        timer = undefined;
      }
      signal?.removeEventListener("abort", finish);
      resolve();
    };
    timer = setTimeout(finish, ms);
    signal?.addEventListener("abort", finish, { once: true });
  });
}

/**
 * Subscribe to a run's SSE stream: resumes with `from_seq` from the last
 * `id:` seen, reconnects with exponential backoff capped at 30 s, and stops
 * when the `signal` aborts or a terminal event arrives.
 */
export function subscribeRun(options: SubscribeRunOptions): RunSubscription {
  const {
    runId,
    fromSeq = 0,
    onEvent,
    signal,
    token,
    spaceId,
    baseUrl = API_BASE_URL,
    fetchImpl = fetch,
    minRetryDelayMs = 500,
    maxRetryDelayMs = 30_000,
    maxRetries = Number.POSITIVE_INFINITY,
    sleep = defaultSleep,
    onError,
    onReconnect,
    isTerminal = defaultIsTerminal,
  } = options;

  const controller = new AbortController();
  let closed = false;
  let cursor = String(fromSeq);
  let attempt = 0;

  const close = () => {
    if (closed) return;
    closed = true;
    controller.abort();
  };

  if (signal) {
    if (signal.aborted) close();
    else signal.addEventListener("abort", close, { once: true });
  }

  const headers: Record<string, string> = { Accept: "text/event-stream" };
  if (token) headers.Authorization = `Bearer ${token}`;
  if (spaceId) headers["X-Lanting-Space"] = spaceId;
  const lockedChatToken = getLockedChatUnlockToken();
  if (lockedChatToken) headers["X-Lanting-Locked-Chat"] = lockedChatToken;

  const done = (async () => {
    while (!closed && !controller.signal.aborted) {
      let terminal = false;
      let fatal = false;
      const parser = new SseParser(cursor);
      try {
        const response = await fetchImpl(runEventsUrl(runId, cursor, baseUrl), {
          method: "GET",
          headers,
          signal: controller.signal,
        });
        if (!response.ok) {
          fatal =
            response.status === 401 ||
            response.status === 403 ||
            response.status === 404 ||
            response.status === 410;
          throw new Error(`事件流请求失败：HTTP ${response.status}`);
        }
        if (!response.body) throw new Error("事件流响应没有 body");
        const reader = response.body.pipeThrough(new TextDecoderStream()).getReader();
        try {
          while (!closed) {
            const { done: eof, value } = await reader.read();
            if (eof) break;
            if (value === undefined) continue;
            const rawEvents = parser.push(value);
            cursor = parser.cursor || cursor;
            if (rawEvents.length > 0) attempt = 0;
            for (const raw of rawEvents) {
              const event = normalizeRunEvent(raw);
              onEvent(event);
              if (isTerminal(event)) {
                terminal = true;
                break;
              }
            }
            if (terminal) break;
          }
          if (!terminal) {
            const tail = parser.end();
            if (tail.length > 0) attempt = 0;
            for (const raw of tail) {
              const event = normalizeRunEvent(raw);
              onEvent(event);
              if (isTerminal(event)) {
                terminal = true;
                break;
              }
            }
          }
        } finally {
          try {
            await reader.cancel();
          } catch {
            // The body may already be closed or aborted.
          }
          try {
            reader.releaseLock();
          } catch {
            // Already released.
          }
        }
        cursor = parser.cursor || cursor;
      } catch (error) {
        if (closed || controller.signal.aborted) return;
        onError?.(error);
        if (fatal) return;
      }
      if (closed || controller.signal.aborted) return;
      if (terminal) return;
      if (attempt >= maxRetries) return;
      const delayMs = Math.min(maxRetryDelayMs, minRetryDelayMs * 2 ** attempt);
      attempt += 1;
      onReconnect?.({ attempt, delayMs, fromSeq: cursor });
      await sleep(delayMs, controller.signal);
    }
  })().finally(() => {
    signal?.removeEventListener("abort", close);
  });

  return { done, close };
}
