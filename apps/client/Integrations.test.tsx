import { expect, open, test } from "nsh/test";
import type { StubRequest, StubResponse } from "nsh/test";

import { MODELS, PROJECT_ALPHA, SESSION_ALPHA, USAGE_SUMMARY } from "./src/api-fixtures";

const BASE = "https://api.lanting.example";

type Routes = Record<
  string,
  StubResponse | ((request: StubRequest) => StubResponse | Promise<StubResponse>)
>;

async function openIntegrations(overrides: Routes = {}) {
  const app = await open("./App.tsx", {
    width: 1280,
    height: 800,
    platform: "macos",
    storage: { "auth.token": "test-token" },
    network: {
      [`GET ${BASE}/sessions`]: { body: [SESSION_ALPHA] },
      [`GET ${BASE}/projects`]: { body: [PROJECT_ALPHA] },
      [`GET ${BASE}/models`]: { body: MODELS },
      [`GET ${BASE}/usage`]: { body: USAGE_SUMMARY },
      [`GET ${BASE}/mcp-servers`]: { body: [] },
      [`GET ${BASE}/skills`]: { body: [] },
      ...overrides,
    },
  });
  await app.press("id:settings-button");
  await app.waitFor("id:settings-tab-integrations");
  await app.press("id:settings-tab-integrations");
  await app.waitFor("id:mcp-name-input");
  return app;
}

test("注册 MCP server 后显示并加密标记 bearer", async () => {
  const app = await openIntegrations({
    [`POST ${BASE}/mcp-servers`]: (request) => {
      const body = JSON.parse(request.body ?? "{}");
      return {
        status: 201,
        body: {
          id: "mcp-1",
          name: body.name,
          transport: body.transport,
          endpoint: body.endpoint,
          has_bearer: Boolean(body.bearer),
          oauth_enabled: Boolean(body.oauth_enabled),
          oauth_connected: false,
          allowed_tools: body.allowed_tools,
          approval_policy: body.approval_policy,
          enabled: true,
        },
      };
    },
  });
  await app.type("id:mcp-name-input", "docs");
  await app.type("id:mcp-endpoint-input", "https://mcp.example.invalid/mcp");
  await app.type("id:mcp-bearer-input", "placeholder-token");
  await app.press("id:mcp-oauth-enabled");
  await app.type("id:mcp-oauth-client-id", "client-123");
  await app.type("id:mcp-tools-input", "search, fetch");
  await app.press("id:mcp-create");
  await app.waitFor("id:mcp-row-mcp-1");
  expect(app.texts().some((text) => text.includes("token 已加密"))).toBe(true);

  const post = app
    .requests()
    .find((request) => request.method === "POST" && request.url === `${BASE}/mcp-servers`);
  const body = JSON.parse(post?.body ?? "{}");
  expect(body.transport).toBe("http");
  expect(body.bearer).toBe("placeholder-token");
  expect(body.oauth_enabled).toBe(true);
  expect(body.oauth_client_id).toBe("client-123");
  expect(body.allowed_tools).toEqual(["search", "fetch"]);
});

test("MCP OAuth 连接会打开授权地址、刷新状态并可断开", async () => {
  let server = {
    id: "mcp-oauth",
    name: "oauth-docs",
    transport: "http",
    endpoint: "https://mcp.example.invalid/mcp",
    has_bearer: false,
    oauth_enabled: true,
    oauth_connected: false,
    allowed_tools: [],
    approval_policy: "ask",
    enabled: true,
  };
  const app = await openIntegrations({
    [`GET ${BASE}/mcp-servers`]: () => ({ body: [server] }),
    [`POST ${BASE}/mcp-servers/mcp-oauth/oauth/start`]: {
      body: {
        authorization_url: "https://auth.example.invalid/authorize?state=test-state",
        expires_at: "2026-01-01T00:00:00Z",
      },
    },
    [`DELETE ${BASE}/mcp-servers/mcp-oauth/oauth`]: () => {
      server = { ...server, oauth_connected: false };
      return { body: server };
    },
  });
  await app.press("id:mcp-oauth-connect-mcp-oauth");
  await app.waitUntil(() =>
    app
      .openedUrls()
      .some((url) => url.startsWith("https://auth.example.invalid/authorize")),
  );
  await app.waitFor("id:mcp-oauth-message");

  server = { ...server, oauth_connected: true };
  await app.press("id:mcp-refresh");
  await app.waitFor("id:mcp-oauth-disconnect-mcp-oauth");
  await app.press("id:mcp-oauth-disconnect-mcp-oauth");
  await app.waitUntil(() =>
    app
      .requests()
      .some(
        (request) =>
          request.method === "DELETE" &&
          request.url === `${BASE}/mcp-servers/mcp-oauth/oauth`,
      ),
  );
});

test("导入 SKILL.md 后出现在列表", async () => {
  const app = await openIntegrations({
    [`POST ${BASE}/skills/import`]: {
      status: 201,
      body: [
        {
          id: "skill-1",
          name: "demo",
          description: "Demo skill",
          version: "1.0.0",
          body: "Use it carefully.",
          scripts: [],
          assets: [],
          enabled: true,
        },
      ],
    },
  });
  await app.type(
    "id:skill-markdown-input",
    "---\nname: demo\ndescription: Demo skill\nversion: 1.0.0\n---\nUse it carefully.",
  );
  await app.press("id:skill-import");
  await app.waitFor("id:skill-row-skill-1");
  expect(app.texts()).toContain("Demo skill");
});

test("可以直接编辑 Skill 名称、描述、指令并停用", async () => {
  const skill = {
    id: "skill-1",
    name: "demo",
    description: "Demo skill",
    version: "1.0.0",
    body: "Use it carefully.",
    scripts: [],
    assets: [],
    enabled: true,
  };
  const app = await openIntegrations({
    [`GET ${BASE}/skills`]: { body: [skill] },
    [`PATCH ${BASE}/skills/skill-1`]: (request) => {
      const patch = JSON.parse(request.body ?? "{}");
      return { body: { ...skill, ...patch } };
    },
  });
  await app.waitFor("id:skill-row-skill-1");
  await app.press("id:skill-edit-skill-1");
  await app.waitFor("id:skill-editor");
  await app.clear("id:skill-edit-name");
  await app.type("id:skill-edit-name", "demo-v2");
  await app.clear("id:skill-edit-description");
  await app.type("id:skill-edit-description", "Updated skill");
  await app.clear("id:skill-edit-version");
  await app.type("id:skill-edit-version", "2.0.0");
  await app.clear("id:skill-edit-body");
  await app.type("id:skill-edit-body", "New instructions");
  await app.press("id:skill-edit-enabled");
  await app.press("id:skill-edit-save");
  await app.waitUntil(() =>
    app.texts().some((text) => text.includes("demo-v2")),
  );
  const request = app
    .requests()
    .find(
      (item) =>
        item.method === "PATCH" && item.url === `${BASE}/skills/skill-1`,
    );
  expect(JSON.parse(request?.body ?? "{}")).toEqual({
    name: "demo-v2",
    description: "Updated skill",
    version: "2.0.0",
    body: "New instructions",
    enabled: false,
  });
  expect(app.texts().some((text) => text.includes("已停用"))).toBe(true);
});
