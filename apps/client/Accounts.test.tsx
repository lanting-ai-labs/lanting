import { expect, open, test } from "nsh/test";
import type { StubRequest, StubResponse } from "nsh/test";

import { MODELS, USAGE_SUMMARY } from "./src/api-fixtures";

const BASE = "https://api.lanting.example";
const USER_A = "00000000-0000-0000-0000-000000000bf1";
const USER_B = "00000000-0000-0000-0000-000000000bf2";
const SPACE_A = "00000000-0000-0000-0000-000000000bf3";
const SPACE_B = "00000000-0000-0000-0000-000000000bf4";

type Routes = Record<
  string,
  StubResponse | ((request: StubRequest) => StubResponse | Promise<StubResponse>)
>;

function accountFor(request: StubRequest) {
  const auth = request.headers.authorization ?? request.headers.Authorization;
  if (auth === "Bearer token-b") {
    return {
      user_id: USER_B,
      email: "bob@example.invalid",
      display_name: "Bob",
      tenant_id: "00000000-0000-0000-0000-000000000bf0",
      memberships: [{ space_id: SPACE_B, space_name: "Beta", role: "owner" }],
      preferences: {},
    };
  }
  return {
    user_id: USER_A,
    email: "alice@example.invalid",
    display_name: "Alice",
    tenant_id: "00000000-0000-0000-0000-000000000bf0",
    memberships: [{ space_id: SPACE_A, space_name: "Alpha", role: "owner" }],
    preferences: {},
  };
}

function workspace(): Routes {
  return {
    [`GET ${BASE}/auth/config`]: {
      body: { mode: "dev", features: { experimental: true } },
    },
    [`GET ${BASE}/me`]: (request) => ({ body: accountFor(request) }),
    [`GET ${BASE}/sessions`]: { body: [] },
    [`GET ${BASE}/projects`]: { body: [] },
    [`GET ${BASE}/models`]: { body: MODELS },
    [`GET ${BASE}/usage`]: { body: USAGE_SUMMARY },
    [`GET ${BASE}/agents`]: { body: [] },
    [`GET ${BASE}/prompts`]: { body: [] },
    [`GET ${BASE}/notifications?limit=50`]: { body: [] },
    [`GET ${BASE}/members`]: { body: [] },
    [`GET ${BASE}/invitations`]: { body: [] },
  };
}

test("可以在已保存账号之间切换，登出仅移除当前账号", async () => {
  const accounts = [
    {
      user_id: USER_A,
      email: "alice@example.invalid",
      display_name: "Alice",
    },
    {
      user_id: USER_B,
      email: "bob@example.invalid",
      display_name: "Bob",
    },
  ];
  const app = await open("./App.tsx", {
    width: 1280,
    height: 800,
    platform: "web",
    storage: {
      "auth.token": "token-a",
      "auth.active_account": USER_A,
      "auth.accounts": JSON.stringify(accounts),
      [`auth.token.${USER_A}`]: "token-a",
      [`auth.token.${USER_B}`]: "token-b",
      "workspace.active_space": SPACE_A,
    },
    network: workspace(),
  });

  await app.waitUntil(() => app.texts().includes("alice@example.invalid"), { timeout: 10000 });
  await app.press("id:account-select");
  await app.waitFor("text:Bob");
  await app.press("text:Bob");
  await app.waitUntil(
    () =>
      app
        .requests()
        .some(
          (request) =>
            request.url === `${BASE}/me` &&
            (request.headers.authorization ?? request.headers.Authorization) ===
              "Bearer token-b",
        ),
    { timeout: 10000 },
  );
  await app.waitUntil(() => app.texts().includes("bob@example.invalid"), { timeout: 10000 });
  expect(app.storage()["auth.token"]).toBe("token-b");
  expect(app.storage()["auth.active_account"]).toBe(USER_B);
  expect(app.storage()[`auth.token.${USER_A}`]).toBe("token-a");

  await app.press("id:settings-button");
  await app.waitFor("id:settings-tab-workspace");
  await app.press("id:settings-tab-workspace");
  await app.waitFor(`id:account-row-${USER_A}`);
  await app.press("id:logout-button");
  await app.waitUntil(() => app.texts().includes("已退出登录"), { timeout: 10000 });
  expect(JSON.parse(app.storage()["auth.accounts"] ?? "[]")).toHaveLength(1);
  expect(app.storage()["auth.active_account"]).toBeUndefined();

  await app.press("id:account-select");
  await app.waitFor("text:Alice");
  await app.press("text:Alice");
  await app.waitUntil(() => app.storage()["auth.token"] === "token-a", {
    timeout: 10000,
  });
  await app.waitUntil(() => app.texts().includes("alice@example.invalid"), { timeout: 10000 });
});

test("添加账号会进入独立登录流程并切换到新账号", async () => {
  const accounts = [
    {
      user_id: USER_A,
      email: "alice@example.invalid",
      display_name: "Alice",
    },
  ];
  const app = await open("./App.tsx", {
    width: 1280,
    height: 800,
    platform: "web",
    storage: {
      "auth.token": "token-a",
      "auth.active_account": USER_A,
      "auth.accounts": JSON.stringify(accounts),
      [`auth.token.${USER_A}`]: "token-a",
      "workspace.active_space": SPACE_A,
    },
    network: {
      ...workspace(),
      [`GET ${BASE}/auth/config`]: {
        body: {
          mode: "password",
          password_login: true,
          features: { experimental: true },
        },
      },
      [`POST ${BASE}/auth/password/login`]: {
        body: {
          access_token: "token-b",
          token_type: "Bearer",
          expires_in: 3600,
          user_id: USER_B,
          email: "bob@example.invalid",
          display_name: "Bob",
          tenant_id: "00000000-0000-0000-0000-000000000bf0",
        },
      },
    },
  });

  await app.waitUntil(() => app.texts().includes("alice@example.invalid"));
  await app.press("id:account-select");
  await app.press("text:添加账号");
  await app.waitFor("id:auth-email");
  await app.waitFor("id:add-account-cancel");
  await app.type("id:auth-email", "bob@example.invalid");
  await app.type("id:auth-password", "correct horse battery staple");
  await app.press("id:auth-login");

  await app.waitUntil(() => app.texts().includes("bob@example.invalid"));
  expect(app.storage()["auth.token"]).toBe("token-b");
  expect(app.storage()["auth.active_account"]).toBe(USER_B);
  expect(app.storage()[`auth.token.${USER_A}`]).toBe("token-a");
  expect(JSON.parse(app.storage()["auth.accounts"] ?? "[]")).toHaveLength(2);
});

test("取消添加账号会保持当前账号不变", async () => {
  const accounts = [
    {
      user_id: USER_A,
      email: "alice@example.invalid",
      display_name: "Alice",
    },
  ];
  const app = await open("./App.tsx", {
    width: 1280,
    height: 800,
    platform: "web",
    storage: {
      "auth.token": "token-a",
      "auth.active_account": USER_A,
      "auth.accounts": JSON.stringify(accounts),
      [`auth.token.${USER_A}`]: "token-a",
      "workspace.active_space": SPACE_A,
    },
    network: workspace(),
  });

  await app.waitUntil(() => app.texts().includes("alice@example.invalid"));
  await app.press("id:account-select");
  await app.press("text:添加账号");
  await app.waitFor("id:add-account-cancel");
  await app.press("id:add-account-cancel");
  await app.waitUntil(() => app.texts().includes("alice@example.invalid"));
  expect(app.storage()["auth.token"]).toBe("token-a");
  expect(app.storage()["auth.active_account"]).toBe(USER_A);
});
