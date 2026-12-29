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

  await app.waitUntil(() => app.texts().includes("账号：Alice"), { timeout: 10000 });
  await app.press("id:account-select");
  await app.waitFor("text:Bob · bob@example.invalid");
  await app.press("text:Bob · bob@example.invalid");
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
  await app.waitUntil(() => app.texts().includes("账号：Bob"), { timeout: 10000 });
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
  await app.waitFor("text:Alice · alice@example.invalid");
  await app.press("text:Alice · alice@example.invalid");
  await app.waitUntil(() => app.storage()["auth.token"] === "token-a", {
    timeout: 10000,
  });
  await app.waitUntil(() => app.texts().includes("账号：Alice"), { timeout: 10000 });
});
