import { Storage } from "nsh";

import { API_BASE_URL, TOKEN_STORAGE_KEY } from "./config";
import type { FetchLike } from "./sse";

export interface ApiOptions {
  signal?: AbortSignal;
  baseUrl?: string;
  fetchImpl?: FetchLike;
}

export interface Session {
  id: string;
  title?: string | null;
  created_at?: string;
  updated_at?: string;
}

export interface Run {
  id: string;
  session_id?: string;
  status?: string;
  created_at?: string;
}

/** An API failure: HTTP status (0 when no request was made) and a stable code. */
export class ApiError extends Error {
  readonly status: number;
  readonly code: string;

  constructor(message: string, status: number, code = "ERR_API") {
    super(message);
    this.name = "ApiError";
    this.status = status;
    this.code = code;
  }
}

/** Read the bearer token from `Storage` (key `auth.token`). */
export function readToken(): Promise<string | null> {
  return Storage.getItem(TOKEN_STORAGE_KEY);
}

/** Store the bearer token in `Storage`. */
export function writeToken(token: string): Promise<void> {
  return Storage.setItem(TOKEN_STORAGE_KEY, token);
}

/** Remove the bearer token from `Storage`. */
export function clearToken(): Promise<void> {
  return Storage.removeItem(TOKEN_STORAGE_KEY);
}

async function request<T>(
  method: string,
  path: string,
  body: unknown,
  options: ApiOptions,
): Promise<T> {
  const token = await readToken();
  if (!token) {
    throw new ApiError("未登录：Storage 中没有 auth.token", 0, "ERR_NO_TOKEN");
  }
  const headers: Record<string, string> = {
    Accept: "application/json",
    Authorization: `Bearer ${token}`,
  };
  let payload: string | undefined;
  if (body !== undefined) {
    headers["Content-Type"] = "application/json";
    payload = JSON.stringify(body);
  }
  const base = (options.baseUrl ?? API_BASE_URL).replace(/\/+$/, "");
  const response = await (options.fetchImpl ?? fetch)(`${base}${path}`, {
    method,
    headers,
    body: payload,
    signal: options.signal,
  });
  if (!response.ok) {
    let detail = "";
    try {
      detail = (await response.text()).trim();
    } catch {
      detail = "";
    }
    throw new ApiError(
      `${method} ${path} 失败：${detail || `HTTP ${response.status}`}`,
      response.status,
    );
  }
  if (response.status === 204) return undefined as T;
  const text = await response.text();
  if (!text) return undefined as T;
  return JSON.parse(text) as T;
}

/** List the user's sessions (`GET /sessions`). */
export async function listSessions(options: ApiOptions = {}): Promise<Session[]> {
  const data = await request<Session[] | { sessions?: Session[] }>(
    "GET",
    "/sessions",
    undefined,
    options,
  );
  if (Array.isArray(data)) return data;
  return data?.sessions ?? [];
}

/** Create a session (`POST /sessions`). */
export function createSession(title?: string, options: ApiOptions = {}): Promise<Session> {
  const body = title ? { title } : {};
  return request<Session>("POST", "/sessions", body, options);
}

/** Start a run in a session (`POST /sessions/{sessionId}/runs`). */
export function createRun(
  sessionId: string,
  text: string,
  options: ApiOptions = {},
): Promise<Run> {
  return request<Run>(
    "POST",
    `/sessions/${encodeURIComponent(sessionId)}/runs`,
    { input: { type: "text", text } },
    options,
  );
}

/** Ask the gateway to cancel a run (`POST /runs/{runId}/cancel`). */
export function cancelRun(runId: string, options: ApiOptions = {}): Promise<Run | undefined> {
  return request<Run | undefined>(
    "POST",
    `/runs/${encodeURIComponent(runId)}/cancel`,
    {},
    options,
  );
}
