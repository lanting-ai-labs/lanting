/** Placeholder API origin; point it at the deployed gateway when one exists. */
export const API_BASE_URL = "https://api.lanting.example";

/** Storage key holding the bearer token sent as `Authorization: Bearer <token>`. */
export const TOKEN_STORAGE_KEY = "auth.token";

/** Storage key holding the model the user picked locally (`provider:id`). */
export const MODEL_STORAGE_KEY = "ui.model";

/** OIDC defaults. They share the API host so the network capability stays narrow. */
export const OIDC_ISSUER_STORAGE_KEY = "auth.oidc.issuer";
export const OIDC_CLIENT_ID_STORAGE_KEY = "auth.oidc.client_id";
export const OIDC_REDIRECT_URI_STORAGE_KEY = "auth.oidc.redirect_uri";
export const DEFAULT_OIDC_ISSUER = "https://api.lanting.example/oidc";
export const DEFAULT_OIDC_CLIENT_ID = "lanting-client";
export const DEFAULT_OIDC_REDIRECT_URI = "http://127.0.0.1/callback";
export const OIDC_SCOPES = "openid profile email offline_access";
export const TOKEN_EXPIRES_AT_STORAGE_KEY = "auth.token.expires_at";
