import { expect, open, test } from "nsh/test";
import type { StubRequest, StubResponse } from "nsh/test";

import {
  MODELS,
  PROJECT_ALPHA,
  SESSION_ALPHA,
  USAGE_SUMMARY,
} from "./src/api-fixtures";
import type {
  AuditEvent,
  AuthConfig,
  Me,
  Pat,
  ServiceAccount,
  ServiceAccountToken,
} from "./src/api";

const BASE = "https://api.lanting.example";
const SPACE_ID = "00000000-0000-0000-0000-0000000000d1";
const USER_ID = "00000000-0000-0000-0000-0000000000d2";
const API_KEY_ID = "00000000-0000-0000-0000-0000000000e1";
const SERVICE_ACCOUNT_ID = "00000000-0000-0000-0000-0000000000e2";
const SERVICE_ACCOUNT_TOKEN_ID = "00000000-0000-0000-0000-0000000000e3";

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
      [`GET ${BASE}/service-accounts`]: { body: [] },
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
  expect(app.shows("id:settings-tab-api-keys")).toBe(true);
  await app.press("id:settings-tab-api-keys");
  expect(app.shows("id:api-key-create")).toBe(false);
  expect(app.shows("id:settings-tab-import")).toBe(true);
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

test("owner 可以管理 Service Account、令牌、启停与删除", async () => {
  let accounts: ServiceAccount[] = [];
  let tokens: ServiceAccountToken[] = [];
  const app = await openApp("owner", {
    [`GET ${BASE}/service-accounts`]: () => ({ body: accounts }),
    [`POST ${BASE}/service-accounts`]: (request) => {
      const body = JSON.parse(request.body ?? "{}") as {
        name: string;
        role: ServiceAccount["role"];
      };
      expect(body).toEqual({ name: "release-automation", role: "admin" });
      const created: ServiceAccount = {
        id: SERVICE_ACCOUNT_ID,
        name: body.name,
        role: body.role,
        enabled: true,
        created_by_user_id: USER_ID,
        created_at: "2023-11-14T22:13:20Z",
        updated_at: "2023-11-14T22:13:20Z",
      };
      accounts = [created];
      return { status: 201, body: created };
    },
    [`GET ${BASE}/service-accounts/${SERVICE_ACCOUNT_ID}/tokens`]: () => ({
      body: tokens,
    }),
    [`POST ${BASE}/service-accounts/${SERVICE_ACCOUNT_ID}/tokens`]: (request) => {
      const body = JSON.parse(request.body ?? "{}") as {
        name: string;
        scopes: string[];
        ttl: number;
      };
      expect(body).toEqual({
        name: "production-runner",
        scopes: ["codex"],
        ttl: 30 * 24 * 60 * 60,
      });
      const created: ServiceAccountToken = {
        id: SERVICE_ACCOUNT_TOKEN_ID,
        service_account_id: SERVICE_ACCOUNT_ID,
        name: body.name,
        scopes: body.scopes,
        expires_at: "2023-12-14T22:13:20Z",
        created_by_user_id: USER_ID,
        created_at: "2023-11-14T22:13:20Z",
        token: "lanting_sa_test_token_once",
      };
      tokens = [{ ...created, token: undefined }];
      return { status: 201, body: created };
    },
    [`DELETE ${BASE}/service-accounts/${SERVICE_ACCOUNT_ID}/tokens/${SERVICE_ACCOUNT_TOKEN_ID}`]:
      () => {
        tokens = tokens.map((token) => ({
          ...token,
          revoked_at: "2023-11-14T22:14:20Z",
        }));
        return { body: tokens[0] };
      },
    [`PATCH ${BASE}/service-accounts/${SERVICE_ACCOUNT_ID}`]: (request) => {
      const body = JSON.parse(request.body ?? "{}") as { enabled: boolean };
      expect(body.enabled).toBe(false);
      accounts = accounts.map((account) => ({
        ...account,
        enabled: false,
        updated_at: "2023-11-14T22:15:20Z",
      }));
      tokens = tokens.map((token) => ({
        ...token,
        revoked_at: token.revoked_at ?? "2023-11-14T22:15:20Z",
      }));
      return { body: accounts[0] };
    },
    [`DELETE ${BASE}/service-accounts/${SERVICE_ACCOUNT_ID}`]: () => {
      accounts = [];
      tokens = [];
      return { status: 204 };
    },
  });

  await app.press("id:settings-button");
  await app.waitFor("id:settings-tab-api-keys");
  await app.press("id:settings-tab-api-keys");
  await app.waitFor("id:service-account-name-input");
  await app.type("id:service-account-name-input", "release-automation");
  await app.press("id:service-account-role-admin");
  await app.press("id:service-account-create");
  await app.waitFor(`id:service-account-row-${SERVICE_ACCOUNT_ID}`);

  await app.press(`id:service-account-tokens-${SERVICE_ACCOUNT_ID}`);
  await app.waitFor("id:service-account-token-name-input");
  await app.type("id:service-account-token-name-input", "production-runner");
  await app.press("id:service-account-token-create");
  await app.waitFor("id:service-account-created-token");
  expect(app.texts()).toContain("lanting_sa_test_token_once");

  app.onDialog(() => "撤销");
  await app.press(`id:service-account-token-revoke-${SERVICE_ACCOUNT_TOKEN_ID}`);
  await app.waitFor("text:/已撤销/");

  app.onDialog(() => "停用");
  await app.press(`id:service-account-toggle-${SERVICE_ACCOUNT_ID}`);
  await app.waitUntil(() => app.texts().some((text) => text.includes("已停用")));

  app.onDialog(() => "删除");
  await app.press(`id:service-account-delete-${SERVICE_ACCOUNT_ID}`);
  await app.waitUntil(() => !app.shows(`id:service-account-row-${SERVICE_ACCOUNT_ID}`));
});

test("可以从其他 Agent 预览并导入项目与会话", async () => {
  const importedCounts = {
    custom_instructions: 1,
    projects: 1,
    chats: 1,
    messages: 2,
    memories: 0,
    prompts: 0,
    skills: 0,
    mcp_servers: 0,
    hooks: 0,
    agents: 0,
  };
  const emptyCounts = { ...importedCounts, custom_instructions: 0, projects: 0, chats: 0, messages: 0 };
  const app = await openApp("owner", {
    [`POST ${BASE}/imports/preview`]: (request) => {
      const body = JSON.parse(request.body ?? "{}");
      expect(body.source).toBe("cursor");
      expect(body.payload).toMatchObject({
        custom_instructions: "Always run focused tests.",
        projects: [{ name: "Imported project" }],
      });
      return {
        body: {
          source: "cursor",
          counts: importedCounts,
          conflicts: [],
          warnings: [],
          needs_setup: ["MCP credentials"],
        },
      };
    },
    [`POST ${BASE}/imports`]: (request) => {
      const body = JSON.parse(request.body ?? "{}");
      expect(body.source).toBe("cursor");
      return {
        status: 201,
        body: {
          source: "cursor",
          imported: importedCounts,
          skipped: emptyCounts,
          warnings: [],
          needs_setup: ["MCP credentials"],
          project_ids: ["00000000-0000-0000-0000-000000000101"],
          session_ids: ["00000000-0000-0000-0000-000000000102"],
          agent_ids: [],
        },
      };
    },
  });

  await app.press("id:settings-button");
  await app.waitFor("id:settings-tab-import");
  await app.press("id:settings-tab-import");
  await app.waitFor("id:import-payload-editor");
  await app.press("id:import-source-cursor");
  await app.clear("id:import-payload-editor");
  await app.type(
    "id:import-payload-editor",
    JSON.stringify({
      custom_instructions: "Always run focused tests.",
      projects: [{ name: "Imported project", instructions: "Use Rust" }],
      chats: [
        {
          title: "Imported chat",
          project: "Imported project",
          messages: [
            { role: "user", content: "Hello" },
            { role: "assistant", content: "Hi" },
          ],
        },
      ],
    }),
  );
  await app.press("id:import-preview");
  await app.waitFor("id:import-preview-summary");
  expect(app.texts().some((text) => text.includes("项目 1"))).toBe(true);
  expect(app.texts().some((text) => text.includes("待配置 · MCP credentials"))).toBe(true);

  await app.press("id:import-run");
  await app.waitFor("id:import-result-summary");
  expect(app.texts().some((text) => text.includes("已导入 · 指令 1"))).toBe(true);
});

test("可以扫描 Agent 会话并只导入勾选的会话", async () => {
  const captured: { body?: Record<string, unknown> } = {};
  const app = await openApp("owner", {
    [`POST ${BASE}/imports/scan`]: {
      body: [
        {
          key: ".claude/projects/alpha.jsonl#0",
          title: "Alpha 会话",
          source: "claude-code",
          path: ".claude/projects/alpha.jsonl",
          message_count: 4,
          preview: "alpha preview",
        },
        {
          key: ".claude/projects/beta.jsonl#0",
          title: "Beta 会话",
          source: "claude-code",
          path: ".claude/projects/beta.jsonl",
          message_count: 2,
          preview: "beta preview",
        },
      ],
    },
    [`POST ${BASE}/imports/scan/import`]: (request) => {
      captured.body = JSON.parse(request.body ?? "{}") as Record<string, unknown>;
      return {
        status: 201,
        body: {
          source: "claude-code",
          imported: {
            custom_instructions: 0,
            projects: 0,
            chats: 1,
            messages: 4,
            memories: 0,
            prompts: 0,
            skills: 0,
            mcp_servers: 0,
            hooks: 0,
            agents: 0,
          },
          skipped: {
            custom_instructions: 0,
            projects: 0,
            chats: 0,
            messages: 0,
            memories: 0,
            prompts: 0,
            skills: 0,
            mcp_servers: 0,
            hooks: 0,
            agents: 0,
          },
          warnings: [],
          needs_setup: [],
          project_ids: [],
          session_ids: [],
          agent_ids: [],
        },
      };
    },
  });

  await app.press("id:settings-button");
  await app.waitFor("id:settings-tab-import");
  await app.press("id:settings-tab-import");
  await app.waitFor("id:import-scan");
  await app.press("id:import-scan");
  await app.waitFor("id:import-scan-session-0");
  await app.waitFor("id:import-scan-session-1");
  await app.press("id:import-scan-session-1");
  await app.press("id:import-scan-import");
  await app.waitFor("id:import-scan-result");

  if (!captured.body) throw new Error("import request was not captured");
  expect(captured.body.source).toBe("claude-code");
  expect(captured.body.keys).toEqual([".claude/projects/alpha.jsonl#0"]);
  expect(app.texts().some((text) => text.includes("已导入 · 会话 1"))).toBe(true);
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
