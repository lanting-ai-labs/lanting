export const RUNTIME_ORIGIN = (
  globalThis as typeof globalThis & { location?: { origin?: string } }
).location?.origin;

/**
 * Same-origin when served by the Rust gateway as a Web app; native builds keep
 * the placeholder until configured for their self-hosted domain.
 */
export const API_BASE_URL =
  RUNTIME_ORIGIN && /^https?:\/\//.test(RUNTIME_ORIGIN)
    ? RUNTIME_ORIGIN
    : "https://api.lanting.example";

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
