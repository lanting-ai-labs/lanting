import { expect, open, test } from "nsh/test";
import type { StubRequest, StubResponse } from "nsh/test";

import {
  MODELS,
  PROJECT_ALPHA,
  SESSION_ALPHA,
  USAGE_SUMMARY,
} from "./src/api-fixtures";
import type { AuditEvent, AuthConfig, Me, Pat } from "./src/api";

const BASE = "https://api.lanting.example";
const SPACE_ID = "00000000-0000-0000-0000-0000000000d1";
const USER_ID = "00000000-0000-0000-0000-0000000000d2";
const API_KEY_ID = "00000000-0000-0000-0000-0000000000e1";

type Routes = Record<
  string,
  StubResponse | ((request: StubRequest) => StubResponse | Promise<StubResponse>)
>;

const AUTH_CONFIG: AuthConfig = {
  mode: "dev",
  features: { experimental: true },
};

function me(role: "owner" | "member"): Me {
  return {
    user_id: USER_ID,
    email: "member@example.invalid",
    display_name: "Member",
    tenant_id: "00000000-0000-0000-0000-0000000000d0",
    memberships: [
      {
        space_id: SPACE_ID,
        space_name: "General",
        role,
      },
    ],
  };
}

const AUDIT_EVENT: AuditEvent = {
  id: 7,
  user_id: USER_ID,
  action: "space.update",
  resource: "space",
  metadata: {},
  created_at: "2023-11-14T22:13:20Z",
};

function openApp(role: "owner" | "member", overrides: Routes = {}) {
  return open("./App.tsx", {
    width: 1280,
    height: 800,
    platform: "macos",
    storage: {
      "auth.token": "test-token",
      "workspace.active_space": SPACE_ID,
    },
    network: {
      [`GET ${BASE}/auth/config`]: { body: AUTH_CONFIG },
      [`GET ${BASE}/me`]: { body: me(role) },
      [`GET ${BASE}/sessions`]: { body: [SESSION_ALPHA] },
      [`GET ${BASE}/sessions/${SESSION_ALPHA.id}/messages?limit=200`]: { body: [] },
      [`GET ${BASE}/projects`]: { body: [PROJECT_ALPHA] },
      [`GET ${BASE}/models`]: { body: MODELS },
      [`GET ${BASE}/usage`]: { body: USAGE_SUMMARY },
      [`GET ${BASE}/credentials`]: { body: [] },
      [`GET ${BASE}/members`]: { body: [] },
      [`GET ${BASE}/invitations`]: { body: [] },
      ...overrides,
    },
  });
}

test("owner 可以在设置中查看当前空间的审计事件", async () => {
  const app = await openApp("owner", {
    [`GET ${BASE}/audit-events?limit=200`]: { body: [AUDIT_EVENT] },
  });

  await app.press("id:settings-button");
  await app.waitFor("id:settings-tab-audit");
  await app.press("id:settings-tab-audit");
  await app.waitFor("id:audit-list");
  await app.waitFor("text:space.update");

  expect(app.texts()).toContain("space.update");
  expect(app.texts().some((text) => text.includes(`user=${USER_ID}`))).toBe(true);
});

test("owner 可以导出并复制审计事件", async () => {
  const app = await openApp("owner", {
    [`GET ${BASE}/audit-events?limit=200`]: { body: [AUDIT_EVENT] },
    [`GET ${BASE}/audit-events/export?format=json&limit=1000`]: {
      body: JSON.stringify([AUDIT_EVENT]),
    },
  });

  await app.press("id:settings-button");
  await app.waitFor("id:settings-tab-audit");
  await app.press("id:settings-tab-audit");
  await app.waitFor("id:audit-export");
  await app.press("id:audit-export");
  await app.waitUntil(() =>
    app
      .requests()
      .some(
        (request) =>
          request.method === "GET" &&
          request.url === `${BASE}/audit-events/export?format=json&limit=1000`,
      ),
  );
  await app.waitFor("id:audit-export-message");
});

test("owner 可以按关键词导出合规会话", async () => {
  const app = await openApp("owner", {
    [`GET ${BASE}/audit-events?limit=200`]: { body: [AUDIT_EVENT] },
    [`GET ${BASE}/compliance/export?format=jsonl&q=needle&limit=100`]: {
      body: '{"id":"conversation-1","messages":[]}\n',
    },
  });

  await app.press("id:settings-button");
  await app.waitFor("id:settings-tab-audit");
  await app.press("id:settings-tab-audit");
  await app.waitFor("id:compliance-query-input");
  await app.type("id:compliance-query-input", "needle");
  await app.press("id:compliance-export");
  await app.waitUntil(() =>
    app
      .requests()
      .some(
        (request) =>
          request.method === "GET" &&
          request.url ===
            `${BASE}/compliance/export?format=jsonl&q=needle&limit=100`,
      ),
  );
  await app.waitFor("id:compliance-export-message");
});

test("member 不显示审计入口", async () => {
  const app = await openApp("member");

  await app.press("id:settings-button");
  await app.waitFor("id:settings-tab-workspace");
  expect(app.shows("id:settings-tab-audit")).toBe(false);
  expect(app.shows("id:settings-tab-api-keys")).toBe(false);
});

test("owner 可以创建并撤销 API 密钥", async () => {
  let keys: Pat[] = [];
  const app = await openApp("owner", {
    [`GET ${BASE}/api-keys`]: () => ({ body: keys }),
    [`POST ${BASE}/api-keys`]: (request) => {
      const body = JSON.parse(request.body ?? "{}") as { name: string; scopes: string[] };
      const created: Pat = {
        id: API_KEY_ID,
        name: body.name,
        scopes: body.scopes,
        created_at: "2023-11-14T22:13:20Z",
        token: "lanting_test_token_once",
      };
      keys = [created];
      return { status: 201, body: created };
    },
    [`DELETE ${BASE}/api-keys/${API_KEY_ID}`]: () => {
      keys = keys.map((key) => ({
        ...key,
        token: undefined,
        revoked_at: "2023-11-14T22:14:20Z",
      }));
      return { status: 204 };
    },
  });

  await app.press("id:settings-button");
  await app.waitFor("id:settings-tab-api-keys");
  await app.press("id:settings-tab-api-keys");
  await app.waitFor("id:api-key-name-input");
  await app.type("id:api-key-name-input", "ci-bot");
  await app.type("id:api-key-scopes-input", "mcp:read, sessions:write");
  await app.press("id:api-key-create");
  await app.waitFor("id:api-key-created-token");
  expect(app.texts()).toContain("lanting_test_token_once");

  const post = app
    .requests()
    .find((request) => request.method === "POST" && request.url === `${BASE}/api-keys`);
  expect(JSON.parse(post?.body ?? "{}")).toEqual({
    name: "ci-bot",
    scopes: ["mcp:read", "sessions:write"],
  });

  app.onDialog(() => "撤销");
  await app.press(`id:api-key-revoke-${API_KEY_ID}`);
  await app.waitUntil(() =>
    app
      .requests()
      .some(
        (request) =>
          request.method === "DELETE" && request.url === `${BASE}/api-keys/${API_KEY_ID}`,
      ),
  );
  await app.waitFor("text:/已撤销/");
});

test("owner 可以重命名并二次确认删除当前空间", async () => {
  const app = await openApp("owner", {
    [`PATCH ${BASE}/spaces/${SPACE_ID}`]: { body: { id: SPACE_ID, name: "研发空间" } },
    [`DELETE ${BASE}/spaces/${SPACE_ID}`]: { status: 204 },
  });

  await app.press("id:settings-button");
  await app.waitFor("id:settings-tab-workspace");
  await app.press("id:settings-tab-workspace");
  await app.waitFor("id:current-space-name");

  await app.clear("id:current-space-name");
  await app.type("id:current-space-name", "研发空间");
  await app.press("id:rename-space");
  await app.waitFor("text:空间已重命名");

  const patch = app
    .requests()
    .find(
      (request) =>
        request.method === "PATCH" && request.url === `${BASE}/spaces/${SPACE_ID}`,
    );
  expect(JSON.parse(patch?.body ?? "{}")).toEqual({ name: "研发空间" });

  app.onDialog(() => "删除");
  await app.press("id:delete-space");
  await app.waitUntil(() =>
    app
      .requests()
      .some(
        (request) =>
          request.method === "DELETE" && request.url === `${BASE}/spaces/${SPACE_ID}`,
      ),
  );
});
