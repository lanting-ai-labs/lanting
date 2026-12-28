import { expect, test } from "nsh/test";

import {
  buildAuthorizationUrl,
  buildSamlLoginUrl,
  createPkcePair,
  isWebOidcCallbackPath,
  pkceChallenge,
} from "./auth";

test("PKCE S256 匹配 RFC 7636 测试向量", async () => {
  const pair = await pkceChallenge("dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk");
  expect(pair.method).toBe("S256");
  expect(pair.challenge).toBe("E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM");
  const generated = await createPkcePair();
  expect(generated.verifier.length).toBeGreaterThanOrEqual(43);
  expect(generated.challenge).not.toBe(generated.verifier);
});

test("授权地址包含 state、nonce 与 PKCE 参数", async () => {
  const fetcher = async () =>
    new Response(
      JSON.stringify({
        issuer: "https://api.lanting.example/oidc",
        authorization_endpoint: "https://api.lanting.example/oidc/authorize",
        token_endpoint: "https://api.lanting.example/oidc/token",
      }),
      { status: 200, headers: { "content-type": "application/json" } },
    );
  const url = await buildAuthorizationUrl(
    {
      issuer: "https://api.lanting.example/oidc",
      clientId: "lanting-client",
      redirectUri: "lanting://auth/callback",
      scopes: "openid profile",
    },
    { verifier: "verifier", challenge: "challenge", method: "S256" },
    "state-1",
    "nonce-1",
    fetcher,
  );
  expect(url).toContain("code_challenge=challenge");
  expect(url).toContain("code_challenge_method=S256");
  expect(url).toContain("state=state-1");
  expect(url).toContain("nonce=nonce-1");
  expect(url).toContain("redirect_uri=lanting%3A%2F%2Fauth%2Fcallback");
});

test("Web OIDC 回调路径只消费 code/error 响应", () => {
  expect(isWebOidcCallbackPath("/auth/callback", "?code=abc&state=1")).toBe(true);
  expect(isWebOidcCallbackPath("/auth/callback", "?saml_code=abc&state=1")).toBe(true);
  expect(isWebOidcCallbackPath("/auth/callback", "?error=access_denied")).toBe(true);
  expect(isWebOidcCallbackPath("/auth/callback", "")).toBe(false);
  expect(isWebOidcCallbackPath("/", "?code=abc")).toBe(false);
});

test("SAML 登录地址携带网关路径、回调与 state", () => {
  const url = buildSamlLoginUrl(
    {
      loginPath: "/auth/saml/login",
      exchangePath: "/auth/saml/exchange",
      metadataPath: "/auth/saml/metadata",
    },
    "lanting://auth/callback",
    "state-1234567890",
    "https://api.lanting.example",
  );
  expect(url).toContain("https://api.lanting.example/auth/saml/login?");
  expect(url).toContain("redirect_uri=lanting%3A%2F%2Fauth%2Fcallback");
  expect(url).toContain("state=state-1234567890");
});
