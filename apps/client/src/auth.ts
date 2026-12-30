import { openUrl, platform, Storage, UrlScheme } from "nsh";
import { Loopback } from "client-native";

import {
  API_BASE_URL,
  DEFAULT_OIDC_CLIENT_ID,
  DEFAULT_OIDC_ISSUER,
  DEFAULT_OIDC_REDIRECT_URI,
  OIDC_CLIENT_ID_STORAGE_KEY,
  OIDC_ISSUER_STORAGE_KEY,
  OIDC_REDIRECT_URI_STORAGE_KEY,
  OIDC_SCOPES,
  RUNTIME_ORIGIN,
  TOKEN_EXPIRES_AT_STORAGE_KEY,
  resolveRuntimeLocation,
} from "./config";
import { clearToken, getAuthConfig, writeToken } from "./api";
import { removeRefreshToken, storeRefreshToken } from "./vault";

const VERIFIER_KEY = "auth.oidc.pkce.verifier";
const STATE_KEY = "auth.oidc.state";
const NONCE_KEY = "auth.oidc.nonce";
const PENDING_CONFIG_KEY = "auth.oidc.pending";
const SAML_STATE_KEY = "auth.saml.state";
const SAML_EXCHANGE_KEY = "auth.saml.exchange";

export interface OidcConfig {
  issuer: string;
  clientId: string;
  redirectUri: string;
  scopes?: string;
}

export interface SamlLoginConfig {
  loginPath: string;
  exchangePath: string;
  metadataPath: string;
}

export interface OidcDiscovery {
  issuer: string;
  authorization_endpoint: string;
  token_endpoint: string;
}

export interface PkcePair {
  verifier: string;
  challenge: string;
  method: "S256";
}

export interface TokenResponse {
  access_token: string;
  token_type?: string;
  expires_in?: number;
  refresh_token?: string;
  id_token?: string;
}

export type AuthFetch = (input: string, init?: RequestInit) => Promise<Response>;

type TokenListener = (token: TokenResponse) => void;
const tokenListeners = new Set<TokenListener>();

/** Subscribes to tokens completed by either loopback or custom-scheme login. */
export function subscribeAuthToken(listener: TokenListener): () => void {
  tokenListeners.add(listener);
  return () => tokenListeners.delete(listener);
}

function notifyAuthToken(token: TokenResponse): void {
  for (const listener of tokenListeners) listener(token);
}

function base64Url(bytes: Uint8Array): string {
  let binary = "";
  for (const byte of bytes) binary += String.fromCharCode(byte);
  return btoa(binary).replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/g, "");
}

function randomUrlSafe(byteCount: number): string {
  const bytes = new Uint8Array(byteCount);
  crypto.getRandomValues(bytes);
  return base64Url(bytes);
}

/** RFC 7636 S256 PKCE pair. */
export async function createPkcePair(): Promise<PkcePair> {
  const verifier = randomUrlSafe(48);
  return pkceChallenge(verifier);
}

/** Derives the S256 challenge for an existing verifier. */
export async function pkceChallenge(verifier: string): Promise<PkcePair> {
  const digest = await crypto.subtle.digest(
    "SHA-256",
    new TextEncoder().encode(verifier),
  );
  return {
    verifier,
    challenge: base64Url(new Uint8Array(digest)),
    method: "S256",
  };
}

/** Reads the runtime OIDC configuration from Storage with placeholder defaults. */
export async function getOidcConfig(): Promise<OidcConfig> {
  try {
    const publicConfig = await getAuthConfig();
    if (publicConfig.oidc) {
      const runtimeRedirect =
        RUNTIME_ORIGIN && /^https?:\/\//.test(RUNTIME_ORIGIN)
          ? `${RUNTIME_ORIGIN.replace(/\/+$/, "")}/auth/callback`
          : DEFAULT_OIDC_REDIRECT_URI;
      return {
        issuer: publicConfig.oidc.issuer,
        clientId: publicConfig.oidc.client_id,
        redirectUri:
          (await Storage.getItem(OIDC_REDIRECT_URI_STORAGE_KEY))?.trim() || runtimeRedirect,
        scopes: publicConfig.oidc.scopes,
      };
    }
  } catch {
    // Offline/dev fallback keeps the locally configured OIDC settings usable.
  }
  const [issuer, clientId, redirectUri] = await Promise.all([
    Storage.getItem(OIDC_ISSUER_STORAGE_KEY),
    Storage.getItem(OIDC_CLIENT_ID_STORAGE_KEY),
    Storage.getItem(OIDC_REDIRECT_URI_STORAGE_KEY),
  ]);
  return {
    issuer: issuer?.trim() || DEFAULT_OIDC_ISSUER,
    clientId: clientId?.trim() || DEFAULT_OIDC_CLIENT_ID,
    redirectUri: redirectUri?.trim() || DEFAULT_OIDC_REDIRECT_URI,
    scopes: OIDC_SCOPES,
  };
}

/** Persists non-secret OIDC settings. */
export async function saveOidcConfig(config: OidcConfig): Promise<void> {
  await Promise.all([
    Storage.setItem(OIDC_ISSUER_STORAGE_KEY, config.issuer.trim()),
    Storage.setItem(OIDC_CLIENT_ID_STORAGE_KEY, config.clientId.trim()),
    Storage.setItem(OIDC_REDIRECT_URI_STORAGE_KEY, config.redirectUri.trim()),
  ]);
}

/** Reads the runtime SAML endpoint configuration, when enabled. */
export async function getSamlConfig(): Promise<SamlLoginConfig | null> {
  try {
    const config = await getAuthConfig();
    if (!config.saml) return null;
    return {
      loginPath: config.saml.login_path,
      exchangePath: config.saml.exchange_path,
      metadataPath: config.saml.metadata_path,
    };
  } catch {
    return null;
  }
}

/** Whether the deployment advertises SAML SSO. */
export async function samlLoginAvailable(): Promise<boolean> {
  return (await getSamlConfig()) !== null;
}

/** Builds the gateway SAML login URL with a client callback and state. */
export function buildSamlLoginUrl(
  config: SamlLoginConfig,
  redirectUri: string,
  state: string,
  baseUrl: string = API_BASE_URL,
): string {
  const url = new URL(
    `${baseUrl.replace(/\/+$/, "")}${config.loginPath}`,
  );
  url.searchParams.set("redirect_uri", redirectUri);
  url.searchParams.set("state", state);
  return url.toString();
}

export async function discoverOidc(
  issuer: string,
  fetchImpl: AuthFetch = fetch,
): Promise<OidcDiscovery> {
  const base = issuer.replace(/\/+$/, "");
  const response = await fetchImpl(`${base}/.well-known/openid-configuration`, {
    headers: { Accept: "application/json" },
  });
  if (!response.ok) {
    throw new Error(`OIDC discovery failed (HTTP ${response.status})`);
  }
  return (await response.json()) as OidcDiscovery;
}

export async function buildAuthorizationUrl(
  config: OidcConfig,
  pkce: PkcePair,
  state: string,
  nonce: string,
  fetchImpl: AuthFetch = fetch,
): Promise<string> {
  const discovery = await discoverOidc(config.issuer, fetchImpl);
  const url = new URL(discovery.authorization_endpoint);
  url.searchParams.set("response_type", "code");
  url.searchParams.set("client_id", config.clientId);
  url.searchParams.set("redirect_uri", config.redirectUri);
  url.searchParams.set("scope", config.scopes ?? OIDC_SCOPES);
  url.searchParams.set("state", state);
  url.searchParams.set("nonce", nonce);
  url.searchParams.set("code_challenge", pkce.challenge);
  url.searchParams.set("code_challenge_method", pkce.method);
  return url.toString();
}

function decodeJwtPayload(token: string): Record<string, unknown> | null {
  const part = token.split(".")[1];
  if (!part) return null;
  try {
    const normalized = part.replace(/-/g, "+").replace(/_/g, "/");
    const padded = normalized.padEnd(Math.ceil(normalized.length / 4) * 4, "=");
    return JSON.parse(atob(padded)) as Record<string, unknown>;
  } catch {
    return null;
  }
}

async function exchangeToken(
  config: OidcConfig,
  code: string,
  verifier: string,
  fetchImpl: AuthFetch = fetch,
): Promise<TokenResponse> {
  const discovery = await discoverOidc(config.issuer, fetchImpl);
  const body = new URLSearchParams({
    grant_type: "authorization_code",
    client_id: config.clientId,
    code,
    redirect_uri: config.redirectUri,
    code_verifier: verifier,
  });
  const response = await fetchImpl(discovery.token_endpoint, {
    method: "POST",
    headers: {
      Accept: "application/json",
      "Content-Type": "application/x-www-form-urlencoded",
    },
    body,
  });
  if (!response.ok) {
    throw new Error(`OIDC token exchange failed (HTTP ${response.status})`);
  }
  const token = (await response.json()) as TokenResponse;
  if (!token.access_token) throw new Error("OIDC response omitted access_token");
  return token;
}

/** Starts Authorization Code + PKCE using the system browser and app scheme. */
export async function beginOidcLogin(overrides?: Partial<OidcConfig>): Promise<string> {
  const config = { ...(await getOidcConfig()), ...overrides };
  const desktop = platform.os === "macos" || platform.os === "windows" || platform.os === "linux";
  const useLoopback =
    desktop &&
    (config.redirectUri === DEFAULT_OIDC_REDIRECT_URI ||
      config.redirectUri.startsWith("http://127.0.0.1"));
  if (useLoopback) {
    const port = await Loopback.start();
    config.redirectUri = `http://127.0.0.1:${port}/callback`;
  }
  const pkce = await createPkcePair();
  const state = randomUrlSafe(24);
  const nonce = randomUrlSafe(24);
  const authorizationUrl = await buildAuthorizationUrl(config, pkce, state, nonce);
  await Promise.all([
    Storage.setItem(VERIFIER_KEY, pkce.verifier),
    Storage.setItem(STATE_KEY, state),
    Storage.setItem(NONCE_KEY, nonce),
    Storage.setItem(PENDING_CONFIG_KEY, JSON.stringify(config)),
  ]);
  const result = await openUrl(authorizationUrl);
  if (!result.opened) {
    if (useLoopback) await Loopback.cancel();
    throw new Error("no system browser is available for OIDC login");
  }
  if (useLoopback) {
    try {
      for (let attempt = 0; attempt < 1500; attempt += 1) {
        const callback = await Loopback.poll();
        if (callback) {
          await completeOidcLogin(callback);
          return authorizationUrl;
        }
        await new Promise((resolve) => setTimeout(resolve, 200));
      }
      throw new Error("OIDC loopback callback timed out");
    } finally {
      await Loopback.cancel();
    }
  }
  return authorizationUrl;
}

/** Completes the callback, verifies state/nonce and stores the access token. */
export async function completeOidcLogin(
  callbackUrl: string,
  fetchImpl: AuthFetch = fetch,
): Promise<TokenResponse> {
  const callback = new URL(callbackUrl);
  const oauthError = callback.searchParams.get("error");
  if (oauthError) {
    throw new Error(
      `OIDC login failed: ${oauthError}${callback.searchParams.get("error_description") ? ` (${callback.searchParams.get("error_description")})` : ""}`,
    );
  }
  const code = callback.searchParams.get("code");
  const state = callback.searchParams.get("state");
  const [expectedState, verifier, nonce, rawConfig] = await Promise.all([
    Storage.getItem(STATE_KEY),
    Storage.getItem(VERIFIER_KEY),
    Storage.getItem(NONCE_KEY),
    Storage.getItem(PENDING_CONFIG_KEY),
  ]);
  await Promise.all([
    Storage.removeItem(STATE_KEY),
    Storage.removeItem(VERIFIER_KEY),
    Storage.removeItem(NONCE_KEY),
    Storage.removeItem(PENDING_CONFIG_KEY),
  ]);
  if (!code || !state || !expectedState || state !== expectedState || !verifier || !rawConfig) {
    throw new Error("OIDC callback state or PKCE verifier is invalid");
  }
  const config = JSON.parse(rawConfig) as OidcConfig;
  const token = await exchangeToken(config, code, verifier, fetchImpl);
  if (token.id_token && nonce) {
    const claims = decodeJwtPayload(token.id_token);
    if (claims?.nonce !== nonce) throw new Error("OIDC ID token nonce mismatch");
  }
  await writeToken(token.access_token);
  if (token.refresh_token) {
    await storeRefreshToken(token.refresh_token);
  }
  if (token.expires_in) {
    await Storage.setItem(
      TOKEN_EXPIRES_AT_STORAGE_KEY,
      String(Date.now() + token.expires_in * 1000),
    );
  } else {
    await Storage.removeItem(TOKEN_EXPIRES_AT_STORAGE_KEY);
  }
  notifyAuthToken(token);
  return token;
}

/** Starts SAML 2.0 SP-initiated login through the gateway and system browser. */
export async function beginSamlLogin(): Promise<string> {
  const config = await getSamlConfig();
  if (!config) throw new Error("SAML SSO is not enabled on this server");
  const desktop =
    platform.os === "macos" ||
    platform.os === "windows" ||
    platform.os === "linux";
  const webOrigin =
    RUNTIME_ORIGIN && /^https?:\/\//.test(RUNTIME_ORIGIN)
      ? RUNTIME_ORIGIN.replace(/\/+$/, "")
      : null;
  let redirectUri = webOrigin
    ? `${webOrigin}/auth/callback`
    : "lanting://auth/callback";
  let loopback = false;
  if (desktop && !webOrigin) {
    const port = await Loopback.start();
    redirectUri = `http://127.0.0.1:${port}/callback`;
    loopback = true;
  }
  const state = randomUrlSafe(24);
  await Promise.all([
    Storage.setItem(SAML_STATE_KEY, state),
    Storage.setItem(SAML_EXCHANGE_KEY, config.exchangePath),
  ]);
  const loginUrl = buildSamlLoginUrl(config, redirectUri, state);
  const result = await openUrl(loginUrl);
  if (!result.opened) {
    if (loopback) await Loopback.cancel();
    throw new Error("no system browser is available for SAML login");
  }
  if (loopback) {
    try {
      for (let attempt = 0; attempt < 1500; attempt += 1) {
        const callback = await Loopback.poll();
        if (callback) {
          await completeSamlLogin(callback);
          return loginUrl;
        }
        await new Promise((resolve) => setTimeout(resolve, 200));
      }
      throw new Error("SAML loopback callback timed out");
    } finally {
      await Loopback.cancel();
    }
  }
  return loginUrl;
}

/** Completes the SAML callback and exchanges its one-time code for a session token. */
export async function completeSamlLogin(
  callbackUrl: string,
  fetchImpl: AuthFetch = fetch,
): Promise<TokenResponse> {
  const callback = new URL(callbackUrl);
  const oauthError = callback.searchParams.get("error");
  if (oauthError) {
    throw new Error(
      `SAML login failed: ${oauthError}${callback.searchParams.get("error_description") ? ` (${callback.searchParams.get("error_description")})` : ""}`,
    );
  }
  const code = callback.searchParams.get("saml_code");
  const state = callback.searchParams.get("state");
  const [expectedState, exchangePath] = await Promise.all([
    Storage.getItem(SAML_STATE_KEY),
    Storage.getItem(SAML_EXCHANGE_KEY),
  ]);
  await Promise.all([
    Storage.removeItem(SAML_STATE_KEY),
    Storage.removeItem(SAML_EXCHANGE_KEY),
  ]);
  if (!code || !state || !expectedState || state !== expectedState) {
    throw new Error("SAML callback state or authorization code is invalid");
  }
  const exchange = exchangePath ?? (await getSamlConfig())?.exchangePath;
  if (!exchange) throw new Error("SAML exchange endpoint is unavailable");
  const response = await fetchImpl(
    `${API_BASE_URL.replace(/\/+$/, "")}${exchange}`,
    {
      method: "POST",
      headers: {
        Accept: "application/json",
        "Content-Type": "application/json",
      },
      body: JSON.stringify({ code }),
    },
  );
  if (!response.ok) {
    throw new Error(`SAML token exchange failed (HTTP ${response.status})`);
  }
  const token = (await response.json()) as TokenResponse;
  if (!token.access_token) {
    throw new Error("SAML exchange response omitted access_token");
  }
  await writeToken(token.access_token);
  if (token.expires_in) {
    await Storage.setItem(
      TOKEN_EXPIRES_AT_STORAGE_KEY,
      String(Date.now() + token.expires_in * 1000),
    );
  } else {
    await Storage.removeItem(TOKEN_EXPIRES_AT_STORAGE_KEY);
  }
  notifyAuthToken(token);
  return token;
}

/** Watches custom-scheme callbacks while the app is running. */
export function watchOidcCallbacks(
  onError: (error: unknown) => void,
): () => void {
  return UrlScheme.on("open", async ({ url }) => {
    if (!url.startsWith("lanting://auth/callback")) return;
    try {
      const callback = new URL(url);
      const samlState = await Storage.getItem(SAML_STATE_KEY);
      if (callback.searchParams.has("saml_code") || (callback.searchParams.has("error") && samlState)) {
        await completeSamlLogin(url);
      } else {
        await completeOidcLogin(url);
      }
    } catch (error) {
      onError(error);
    }
  });
}

/**
 * Completes a same-origin Web OIDC redirect (`/auth/callback?code=...`).
 * Native and desktop flows are handled by the scheme/loopback listeners.
 */
export async function completeWebOidcCallback(
  fetchImpl: AuthFetch = fetch,
): Promise<TokenResponse | null> {
  const runtime = globalThis as typeof globalThis & {
    top?: {
      history?: {
        replaceState: (data: unknown, unused: string, url?: string) => void;
      };
    };
    history?: { replaceState: (data: unknown, unused: string, url?: string) => void };
  };
  const location = resolveRuntimeLocation();
  if (
    !location?.href ||
    !isWebOidcCallbackPath(location.pathname, location.search)
  ) {
    return null;
  }
  const replaceUrl = (url: string): void => {
    try {
      runtime.top?.history?.replaceState({}, "", url);
      return;
    } catch {
      // Cross-origin top windows are unreadable; fall back to the local history.
    }
    runtime.history?.replaceState({}, "", url);
  };
  try {
    const callback = new URL(location.href);
    const samlState = await Storage.getItem(SAML_STATE_KEY);
    const isSaml =
      callback.searchParams.has("saml_code") ||
      (callback.searchParams.has("error") && Boolean(samlState));
    const token = isSaml
      ? await completeSamlLogin(location.href, fetchImpl)
      : await completeOidcLogin(location.href, fetchImpl);
    replaceUrl("/");
    return token;
  } catch (error) {
    replaceUrl("/");
    throw error;
  }
}

/** Whether a Web location carries an OIDC authorization response. */
export function isWebOidcCallbackPath(
  pathname: string | undefined,
  search: string | undefined,
): boolean {
  if (!pathname?.endsWith("/auth/callback")) return false;
  const params = new URLSearchParams(search ?? "");
  return params.has("code") || params.has("saml_code") || params.has("error");
}

/** Clears the local OIDC session material. */
export async function clearOidcSession(): Promise<void> {
  await Promise.all([clearToken(), removeRefreshToken()]);
  await Promise.all([
    Storage.removeItem(TOKEN_EXPIRES_AT_STORAGE_KEY),
    Storage.removeItem("auth.oidc.pkce.verifier"),
    Storage.removeItem("auth.oidc.state"),
    Storage.removeItem("auth.oidc.nonce"),
    Storage.removeItem(SAML_STATE_KEY),
    Storage.removeItem(SAML_EXCHANGE_KEY),
  ]);
}
