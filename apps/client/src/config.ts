import { platform, Storage } from "nsh";
import { ClientConfig as NativeClientConfig } from "client-native";

export interface RuntimeLocation {
  origin?: string;
  href?: string;
  pathname?: string;
  search?: string;
}

interface RuntimeGlobal {
  location?: RuntimeLocation;
  top?: { location?: RuntimeLocation; history?: unknown };
  document?: { baseURI?: string };
}

function runtimeGlobal(): RuntimeGlobal {
  return globalThis as unknown as RuntimeGlobal;
}

/**
 * Resolves the page origin even when NSH runs the Web app inside an
 * `about:blank` iframe: the iframe's own `location.origin` is `"null"`, while
 * the top-level page and the injected `<base href>` carry the real origin.
 */
export function resolveRuntimeOrigin(): string | undefined {
  const runtime = runtimeGlobal();
  const candidates: Array<string | undefined> = [];
  try {
    candidates.push(runtime.top?.location?.origin);
  } catch {
    // Cross-origin top windows are unreadable; fall through to local signals.
  }
  candidates.push(runtime.location?.origin);
  try {
    const base = runtime.document?.baseURI;
    candidates.push(base ? new URL(base).origin : undefined);
  } catch {
    // Ignore malformed or non-URL base documents.
  }
  return candidates.find(
    (candidate): candidate is string =>
      Boolean(candidate) && /^https?:\/\//.test(candidate ?? ""),
  );
}

/** Resolves the real page location for same-origin Web OIDC/SAML callbacks. */
export function resolveRuntimeLocation(): RuntimeLocation | undefined {
  const runtime = runtimeGlobal();
  try {
    const top = runtime.top?.location;
    if (top?.href && /^https?:\/\//.test(top.href)) return top;
  } catch {
    // Cross-origin top windows are unreadable; fall back to the local location.
  }
  const local = runtime.location;
  return local?.href && /^https?:\/\//.test(local.href) ? local : undefined;
}

export const RUNTIME_ORIGIN = resolveRuntimeOrigin();

export interface ClientConfigData {
  serverUrl?: string;
  serverName?: string;
  pluginMarketUrl?: string;
  localProjects?: Record<string, LocalProjectWorkspace>;
}

export interface LocalProjectWorkspace {
  path: string;
  name?: string;
  updatedAt?: string;
}

const CLIENT_CONFIG_STORAGE_KEY = "client.config";
export const DEFAULT_API_BASE_URL = "https://api.lanting.example";

let clientConfig: ClientConfigData = {};
let clientConfigLoaded = false;
let clientConfigLoad: Promise<ClientConfigData> | null = null;

function envApiBaseUrl(): string | undefined {
  try {
    const value = (
      globalThis as {
        process?: { env?: Record<string, string | undefined> };
      }
    ).process?.env?.LANTING_API_BASE_URL?.trim();
    if (value && /^https?:\/\//.test(value)) {
      return value.replace(/\/+$/, "");
    }
  } catch {
    // `process.env` is unavailable in some embeddings; keep the default.
  }
  return undefined;
}

function normalizeServerUrl(raw: unknown): string | undefined {
  if (typeof raw !== "string") return undefined;
  const trimmed = raw.trim().replace(/\/+$/, "");
  if (!trimmed || !/^https?:\/\//.test(trimmed)) return undefined;
  try {
    const url = new URL(trimmed);
    if (url.protocol !== "http:" && url.protocol !== "https:") return undefined;
    return url.toString().replace(/\/+$/, "");
  } catch {
    return undefined;
  }
}

function normalizeLocalPath(raw: unknown): string | undefined {
  if (typeof raw !== "string") return undefined;
  const trimmed = raw.trim();
  if (!trimmed || trimmed.includes("\0") || trimmed.length > 2048) {
    return undefined;
  }
  return trimmed;
}

function sanitizeLocalProjects(
  raw: unknown,
): Record<string, LocalProjectWorkspace> | undefined {
  if (!raw || typeof raw !== "object" || Array.isArray(raw)) return undefined;
  const result: Record<string, LocalProjectWorkspace> = {};
  for (const [key, value] of Object.entries(raw as Record<string, unknown>)) {
    if (!key || !value || typeof value !== "object" || Array.isArray(value)) {
      continue;
    }
    const item = value as Record<string, unknown>;
    const path = normalizeLocalPath(item.path);
    if (!path) continue;
    result[key] = {
      path,
      name:
        typeof item.name === "string" && item.name.trim()
          ? item.name.trim().slice(0, 200)
          : undefined,
      updatedAt:
        typeof item.updatedAt === "string" ? item.updatedAt : undefined,
    };
  }
  return Object.keys(result).length > 0 ? result : undefined;
}

/** Whether the client is the browser build served by the Rust gateway. */
export function isWebClient(): boolean {
  return Boolean(RUNTIME_ORIGIN && /^https?:\/\//.test(RUNTIME_ORIGIN));
}

/** Whether the client runs as a native desktop app with a config file. */
export function isNativeDesktop(): boolean {
  if (isWebClient()) return false;
  const expectedHost =
    platform.os === "macos"
      ? "darwin"
      : platform.os === "windows"
        ? "win32"
        : platform.os === "linux"
          ? "linux"
          : null;
  if (!expectedHost) return false;
  const hostPlatform = (
    globalThis as { process?: { platform?: string } }
  ).process?.platform;
  return !hostPlatform || hostPlatform === expectedHost;
}

function defaultApiBaseUrl(): string {
  if (RUNTIME_ORIGIN && /^https?:\/\//.test(RUNTIME_ORIGIN)) {
    return RUNTIME_ORIGIN.replace(/\/+$/, "");
  }
  return envApiBaseUrl() ?? DEFAULT_API_BASE_URL;
}

/** Current runtime API base; Web uses same-origin, native uses saved config. */
export function apiBaseUrl(): string {
  if (isWebClient()) return defaultApiBaseUrl();
  return normalizeServerUrl(clientConfig.serverUrl) ?? defaultApiBaseUrl();
}

/** Display name of the configured server, when one was saved. */
export function serverDisplayName(): string {
  const name = clientConfig.serverName?.trim();
  if (name) return name;
  try {
    return new URL(apiBaseUrl()).host;
  } catch {
    return apiBaseUrl();
  }
}

/** Loads the native client config file (or Storage fallback) once. */
export function loadClientConfig(): Promise<ClientConfigData> {
  if (clientConfigLoaded) return Promise.resolve(clientConfig);
  if (clientConfigLoad) return clientConfigLoad;
  clientConfigLoad = (async () => {
    let raw: string | null = null;
    if (isNativeDesktop()) {
      try {
        raw = await NativeClientConfig.read();
      } catch {
        // Native config is unavailable in tests and non-desktop embeddings.
      }
    }
    if (!raw) {
      try {
        raw = await Storage.getItem(CLIENT_CONFIG_STORAGE_KEY);
      } catch {
        raw = null;
      }
    }
    if (raw) {
      try {
        const parsed = JSON.parse(raw) as Record<string, unknown>;
        if (parsed && typeof parsed === "object") {
          clientConfig = {
            serverUrl: normalizeServerUrl(parsed.serverUrl),
            serverName:
              typeof parsed.serverName === "string"
                ? parsed.serverName.trim()
                : undefined,
            pluginMarketUrl: normalizeServerUrl(parsed.pluginMarketUrl),
            localProjects: sanitizeLocalProjects(parsed.localProjects),
          };
        }
      } catch {
        clientConfig = {};
      }
    }
    clientConfigLoaded = true;
    return clientConfig;
  })();
  return clientConfigLoad;
}

/** Ensures the config file has been read before issuing a request. */
export function ensureClientConfigLoaded(): Promise<ClientConfigData> {
  return loadClientConfig();
}

/** Saves server connection settings into the client's own config directory. */
export async function saveClientConfig(
  patch: ClientConfigData,
): Promise<ClientConfigData> {
  const next: ClientConfigData = {
    serverUrl: normalizeServerUrl(
      patch.serverUrl !== undefined ? patch.serverUrl : clientConfig.serverUrl,
    ),
    serverName:
      patch.serverName !== undefined
        ? patch.serverName.trim() || undefined
        : clientConfig.serverName,
    pluginMarketUrl: normalizeServerUrl(
      patch.pluginMarketUrl !== undefined
        ? patch.pluginMarketUrl
        : clientConfig.pluginMarketUrl,
    ),
    localProjects:
      patch.localProjects !== undefined
        ? sanitizeLocalProjects(patch.localProjects)
        : clientConfig.localProjects,
  };
  clientConfig = next;
  clientConfigLoaded = true;
  const encoded = JSON.stringify(next);
  if (isNativeDesktop()) {
    try {
      await NativeClientConfig.write(encoded);
    } catch {
      // Fall back to NSH Storage on embeddings without a native config file.
    }
  }
  try {
    await Storage.setItem(CLIENT_CONFIG_STORAGE_KEY, encoded);
  } catch {
    // Storage is best-effort when the native file succeeded.
  }
  return next;
}

/** Clears saved server settings. */
export async function clearClientConfig(): Promise<void> {
  clientConfig = {};
  clientConfigLoaded = true;
  if (isNativeDesktop()) {
    try {
      await NativeClientConfig.write("{}");
    } catch {
      // Ignore unavailable native config.
    }
  }
  try {
    await Storage.removeItem(CLIENT_CONFIG_STORAGE_KEY);
  } catch {
    // Ignore storage errors.
  }
}

/** Absolute path of the native config file, when available. */
export async function clientConfigFilePath(): Promise<string | null> {
  if (!isNativeDesktop()) return null;
  try {
    return await NativeClientConfig.path();
  } catch {
    return null;
  }
}

function localProjectKey(
  serverUrl: string,
  userId: string,
  projectId: string,
): string {
  return `${serverUrl}|${userId}|${projectId}`;
}

/** Reads one device-local project folder binding. */
export async function loadLocalProjectWorkspace(
  projectId: string,
  userId: string,
): Promise<LocalProjectWorkspace | null> {
  await loadClientConfig();
  const server =
    normalizeServerUrl(clientConfig.serverUrl) ?? defaultApiBaseUrl();
  return (
    clientConfig.localProjects?.[
      localProjectKey(server, userId, projectId)
    ] ?? null
  );
}

/** Saves or clears one device-local project folder binding. */
export async function saveLocalProjectWorkspace(
  projectId: string,
  userId: string,
  path: string | null,
): Promise<LocalProjectWorkspace | null> {
  await loadClientConfig();
  const server =
    normalizeServerUrl(clientConfig.serverUrl) ?? defaultApiBaseUrl();
  const key = localProjectKey(server, userId, projectId);
  const next = { ...(clientConfig.localProjects ?? {}) };
  const normalized = normalizeLocalPath(path);
  if (!normalized) {
    delete next[key];
  } else {
    const trimmed = normalized.replace(/[\\/]+$/, "") || normalized;
    next[key] = {
      path: trimmed,
      name: trimmed.split(/[\\/]/).filter(Boolean).pop() ?? trimmed,
      updatedAt: new Date().toISOString(),
    };
  }
  await saveClientConfig({ localProjects: next });
  return next[key] ?? null;
}

/**
 * Initial/default API base kept for modules that need a synchronous value
 * before config loading. Prefer `apiBaseUrl()` in request code.
 */
export const API_BASE_URL = defaultApiBaseUrl();

/** Storage key holding the bearer token sent as `Authorization: Bearer <token>`. */
export const TOKEN_STORAGE_KEY = "auth.token";

/** Storage key holding the model the user picked locally (`provider:id`). */
export const MODEL_STORAGE_KEY = "ui.model";

/** Storage key holding the custom agent (GPT) the user chats with. */
export const AGENT_STORAGE_KEY = "ui.agent";

/** Storage key holding the reasoning effort (`minimal`..`high`). */
export const REASONING_STORAGE_KEY = "ui.reasoning_effort";
/** Storage key holding the run-level tool permission mode. */
export const PERMISSION_MODE_STORAGE_KEY = "ui.permission_mode";
/** OIDC defaults. They share the API host so the network capability stays narrow. */
export const OIDC_ISSUER_STORAGE_KEY = "auth.oidc.issuer";
export const OIDC_CLIENT_ID_STORAGE_KEY = "auth.oidc.client_id";
export const OIDC_REDIRECT_URI_STORAGE_KEY = "auth.oidc.redirect_uri";
export const DEFAULT_OIDC_ISSUER = "https://api.lanting.example/oidc";
export const DEFAULT_OIDC_CLIENT_ID = "lanting-client";
export const DEFAULT_OIDC_REDIRECT_URI = "http://127.0.0.1/callback";
export const OIDC_SCOPES = "openid profile email offline_access";
export const TOKEN_EXPIRES_AT_STORAGE_KEY = "auth.token.expires_at";
/** Storage key holding an OIDC refresh token on desktop/mobile. */
export const REFRESH_TOKEN_STORAGE_KEY = "auth.refresh_token";
/** Storage key holding the currently selected workspace space id. */
export const ACTIVE_SPACE_STORAGE_KEY = "workspace.active_space";
