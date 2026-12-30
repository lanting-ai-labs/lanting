import { expect, open, test } from "nsh/test";

const BASE = "https://lanting.example.test";

test("登录页同时支持平台账号与 OIDC，并可展开自定义 OAuth", async () => {
  const app = await open("./App.tsx", {
    width: 1280,
    height: 800,
    platform: "web",
    storage: {
      "client.config": JSON.stringify({
        serverUrl: BASE,
        serverName: "Lanting",
      }),
    },
    network: {
      [`GET ${BASE}/auth/config`]: {
        body: {
          mode: "oidc",
          password_login: true,
          oidc: {
            issuer: "https://id.example.invalid",
            client_id: "lanting-web",
            scopes: "openid profile email",
          },
          features: { experimental: true },
        },
      },
    },
  });

  await app.waitFor("id:auth-email");
  await app.waitFor("id:auth-password");
  await app.waitFor("id:auth-oidc-login");
  expect(app.texts()).toContain("平台账号登录");
  expect(app.texts()).toContain("使用 OIDC 登录");
  expect(app.texts()).toContain("自定义 OAuth 登录");

  await app.press("id:auth-custom-oauth-toggle");
  await app.waitFor("id:custom-oidc-issuer");
  await app.waitFor("id:custom-oidc-client-id");
  await app.waitFor("id:custom-oidc-redirect-uri");
  await app.waitFor("id:custom-oidc-login");
});
