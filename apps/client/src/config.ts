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

/**
 * Same-origin when served by the Rust gateway as a Web app; native builds read
 * `LANTING_API_BASE_URL` so a desktop install can target a self-hosted server.
 */
export const API_BASE_URL =
  RUNTIME_ORIGIN && /^https?:\/\//.test(RUNTIME_ORIGIN)
    ? RUNTIME_ORIGIN
    : envApiBaseUrl() ?? "https://api.lanting.example";

/** Storage key holding the bearer token sent as `Authorization: Bearer <token>`. */
export const TOKEN_STORAGE_KEY = "auth.token";

/** Storage key holding the model the user picked locally (`provider:id`). */
export const MODEL_STORAGE_KEY = "ui.model";

/** Storage key holding the custom agent (GPT) the user chats with. */
export const AGENT_STORAGE_KEY = "ui.agent";

/** Storage key holding the reasoning effort (`minimal`..`high`). */
export const REASONING_STORAGE_KEY = "ui.reasoning_effort";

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
