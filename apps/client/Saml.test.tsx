import { expect, open, test } from "nsh/test";

import {
  MODELS,
  PROJECT_ALPHA,
  SESSION_ALPHA,
  SESSION_ALPHA_ID,
  USAGE_SUMMARY,
} from "./src/api-fixtures";

const BASE = "https://api.lanting.example";
const SPACE_ID = "00000000-0000-0000-0000-000000000af1";
const USER_ID = "00000000-0000-0000-0000-000000000af2";

function workspace(overrides: Record<string, unknown> = {}) {
  return {
    [`GET ${BASE}/auth/config`]: {
      body: {
        mode: "saml",
        saml: {
          login_path: "/auth/saml/login",
          exchange_path: "/auth/saml/exchange",
          metadata_path: "/auth/saml/metadata",
        },
        features: { experimental: true },
      },
    },
    [`GET ${BASE}/me`]: {
      body: {
        user_id: USER_ID,
        email: "sso.member@example.invalid",
        display_name: "SSO Member",
        tenant_id: "00000000-0000-0000-0000-000000000af0",
        memberships: [{ space_id: SPACE_ID, space_name: "General", role: "owner" }],
        preferences: {},
      },
    },
    [`GET ${BASE}/sessions`]: { body: [SESSION_ALPHA] },
    [`GET ${BASE}/sessions/${SESSION_ALPHA_ID}/messages?limit=200`]: { body: [] },
    [`GET ${BASE}/sessions/${SESSION_ALPHA_ID}/feedback`]: { body: [] },
    [`GET ${BASE}/projects`]: { body: [PROJECT_ALPHA] },
    [`GET ${BASE}/models`]: { body: MODELS },
    [`GET ${BASE}/usage`]: { body: USAGE_SUMMARY },
    ...overrides,
  };
}

test("SAML 启用时设置页提供企业单点登录入口", async () => {
  const app = await open("./App.tsx", {
    width: 1280,
    height: 800,
    platform: "web",
    storage: {
      "auth.token": "test-token",
      "workspace.active_space": SPACE_ID,
    },
    network: workspace(),
  });

  await app.waitFor(`id:session-row-${SESSION_ALPHA_ID}`);
  await app.press("id:settings-button");
  await app.waitFor("id:settings-tab-server");
  await app.press("id:settings-tab-server");
  await app.waitFor("id:saml-login");
  await app.press("id:saml-login");
  await app.waitUntil(() =>
    app.openedUrls().some((url) => url.includes("/auth/saml/login?")),
  );
  const loginUrl = app
    .openedUrls()
    .find((url) => url.includes("/auth/saml/login?"));
  expect(loginUrl).toContain("redirect_uri=lanting%3A%2F%2Fauth%2Fcallback");
  expect(loginUrl).toContain("state=");
  expect(app.texts()).toContain("已在系统浏览器打开企业登录页");
});

test("SAML 回调会用一次性授权码换取会话令牌", async () => {
  const state = "saml-client-state-123456";
  const code = "a".repeat(64);
  const exchanges: Record<string, unknown>[] = [];
  const app = await open("./App.tsx", {
    width: 1280,
    height: 800,
    platform: "web",
    storage: {
      "auth.saml.state": state,
      "auth.saml.exchange": "/auth/saml/exchange",
      "workspace.active_space": SPACE_ID,
    },
    urlScheme: `lanting://auth/callback?saml_code=${code}&state=${state}`,
    network: workspace({
      [`POST ${BASE}/auth/saml/exchange`]: (request: { body?: string | null }) => {
        exchanges.push(JSON.parse(request.body ?? "{}"));
        return {
          body: {
            access_token: "saml-session-token",
            token_type: "Bearer",
            expires_in: 3600,
          },
        };
      },
    }),
  });

  await app.waitFor(`id:session-title-${SESSION_ALPHA_ID}`);
  expect(exchanges).toEqual([{ code }]);
  expect(app.storage()["auth.token"]).toBe("saml-session-token");
  expect(app.storage()["auth.saml.state"]).toBeUndefined();
});
