import { expect, open, test } from "nsh/test";
import type { StubRequest, StubResponse } from "nsh/test";

import { MODELS, PROJECT_ALPHA, SESSION_ALPHA, USAGE_SUMMARY } from "./src/api-fixtures";

const BASE = "https://api.lanting.example";

type Routes = Record<
  string,
  StubResponse | ((request: StubRequest) => StubResponse | Promise<StubResponse>)
>;

async function openIntegrations(
  overrides: Routes = {},
  requestedMode?: "mcp-import" | "mcp-list" | "skill-import" | "skill-list" | "advanced" | "github",
) {
  const routes = Object.keys(overrides);
  const mode =
    requestedMode ??
    (routes.some((route) => route.includes("/github/") || route.includes("/gitlab/"))
      ? "github"
      : routes.some((route) => route.includes("/hooks"))
        ? "advanced"
        : routes.some((route) => route.startsWith("GET") && route.includes("/skills"))
          ? "skill-list"
          : routes.some((route) => route.includes("/skills"))
            ? "skill-import"
            : routes.some((route) => route.startsWith("GET") && route.includes("/mcp-servers"))
              ? "mcp-list"
              : "mcp-import");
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
  if (mode === "github") {
    await app.press("id:settings-tab-api-keys");
    await app.waitFor("id:github-token-input");
  } else {
    await app.press("id:settings-tab-integrations");
    if (mode === "advanced") {
      await app.press("id:settings-tab-extensionConfig");
      await app.waitFor("id:hook-name-input");
    } else if (mode === "skill-import") {
      await app.press("id:mcp-skill-tab-skill");
      await app.press("id:skill-import-open");
      await app.waitFor("id:skill-repository-input");
    } else if (mode === "skill-list") {
      await app.press("id:mcp-skill-tab-skill");
      await app.waitFor("id:mcp-skill-tab-skill");
    } else if (mode === "mcp-import") {
      await app.press("id:mcp-import");
      await app.waitFor("id:mcp-name-input");
    } else {
      await app.waitFor("id:mcp-skill-tab-mcp");
    }
  }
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

test("MCP JSON 配置可以一键导入多个服务", async () => {
  let sequence = 0;
  const app = await openIntegrations({
    [`POST ${BASE}/mcp-servers`]: (request) => {
      sequence += 1;
      const body = JSON.parse(request.body ?? "{}");
      return {
        status: 201,
        body: {
          id: `mcp-json-${sequence}`,
          ...body,
          has_bearer: Boolean(body.bearer),
          oauth_connected: false,
          enabled: true,
        },
      };
    },
  });
  await app.type(
    "id:mcp-json-input",
    JSON.stringify({
      mcpServers: {
        docs: {
          url: "https://docs.example.invalid/mcp",
          headers: { Authorization: "Bearer docs-token" },
        },
        local: { command: "npx", args: ["local-mcp"] },
      },
    }),
  );
  await app.press("id:mcp-json-import");
  await app.waitFor("id:mcp-row-mcp-json-1");
  await app.waitFor("id:mcp-row-mcp-json-2");
  const posts = app
    .requests()
    .filter(
      (request) =>
        request.method === "POST" && request.url === `${BASE}/mcp-servers`,
    );
  expect(posts).toHaveLength(2);
  expect(JSON.parse(posts[0]?.body ?? "{}")).toMatchObject({
    name: "docs",
    transport: "http",
    endpoint: "https://docs.example.invalid/mcp",
    bearer: "docs-token",
  });
  expect(JSON.parse(posts[1]?.body ?? "{}")).toMatchObject({
    name: "local",
    transport: "stdio",
    command: "npx",
    args: ["local-mcp"],
  });
});

test("stdio 位置提供 MCP JSON 一键导入", async () => {
  const app = await openIntegrations({
    [`POST ${BASE}/mcp-servers`]: (request) => {
      const body = JSON.parse(request.body ?? "{}");
      return {
        status: 201,
        body: {
          id: "mcp-stdio-json",
          ...body,
          has_bearer: false,
          oauth_connected: false,
          enabled: true,
        },
      };
    },
  });
  await app.press("id:mcp-transport-stdio");
  await app.waitFor("id:mcp-stdio-json-input");
  await app.type(
    "id:mcp-stdio-json-input",
    JSON.stringify({
      mcpServers: {
        filesystem: {
          command: "npx",
          args: ["-y", "@modelcontextprotocol/server-filesystem", "/workspace"],
        },
      },
    }),
  );
  await app.press("id:mcp-stdio-json-import");
  await app.waitFor("id:mcp-row-mcp-stdio-json");
  const post = app
    .requests()
    .find(
      (request) =>
        request.method === "POST" && request.url === `${BASE}/mcp-servers`,
    );
  expect(JSON.parse(post?.body ?? "{}")).toMatchObject({
    name: "filesystem",
    transport: "stdio",
    command: "npx",
    args: ["-y", "@modelcontextprotocol/server-filesystem", "/workspace"],
  });
});

test("扩展配置不再展示 Skill UI 扩展入口", async () => {
  const app = await openIntegrations({}, "advanced");
  expect(app.shows("id:extension-feed-input")).toBe(false);
  expect(app.shows("id:extension-check")).toBe(false);
  expect(app.texts()).not.toContain("Skill UI 扩展");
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
    oauth_connections: [] as Array<{
      id: string;
      label: string;
      account_hint: string;
      is_default: boolean;
    }>,
    oauth_default_connection_id: null as string | null,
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
      server = {
        ...server,
        oauth_connected: false,
        oauth_connections: [],
        oauth_default_connection_id: null,
      };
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

  server = {
    ...server,
    oauth_connected: true,
    oauth_default_connection_id: "connection-1",
    oauth_connections: [
      {
        id: "connection-1",
        label: "默认账号",
        account_hint: "",
        is_default: true,
      },
    ],
  };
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

test("MCP 可以连接多个账号、切换默认账号并单独断开", async () => {
  let server = {
    id: "mcp-multi",
    name: "multi-account",
    transport: "http",
    endpoint: "https://mcp.example.invalid/mcp",
    has_bearer: false,
    oauth_enabled: true,
    oauth_connected: true,
    oauth_connections: [
      {
        id: "personal",
        label: "个人",
        account_hint: "personal.example.invalid",
        is_default: true,
      },
      {
        id: "work",
        label: "工作",
        account_hint: "work.example.invalid",
        is_default: false,
      },
    ],
    oauth_default_connection_id: "personal",
    allowed_tools: [],
    approval_policy: "ask",
    enabled: true,
  };
  const app = await openIntegrations({
    [`GET ${BASE}/mcp-servers`]: () => ({ body: [server] }),
    [`PUT ${BASE}/mcp-servers/mcp-multi/oauth/work/default`]: () => {
      server = {
        ...server,
        oauth_default_connection_id: "work",
        oauth_connections: server.oauth_connections.map((connection) => ({
          ...connection,
          is_default: connection.id === "work",
        })),
      };
      return { body: server };
    },
    [`DELETE ${BASE}/mcp-servers/mcp-multi/oauth/personal`]: () => {
      server = {
        ...server,
        oauth_connections: server.oauth_connections
          .filter((connection) => connection.id !== "personal")
          .map((connection) => ({ ...connection, is_default: true })),
      };
      return { body: server };
    },
    [`POST ${BASE}/mcp-servers/mcp-multi/oauth/start`]: {
      body: {
        authorization_url: "https://auth.example.invalid/authorize?state=multi",
        expires_at: "2026-01-01T00:00:00Z",
      },
    },
  });

  await app.waitFor("id:mcp-oauth-account-mcp-multi-work");
  await app.press("id:mcp-oauth-default-mcp-multi-work");
  await app.waitUntil(() => app.texts().some((text) => text.includes("工作 · 默认")));
  await app.press("id:mcp-oauth-disconnect-mcp-multi-personal");
  await app.waitUntil(() =>
    app
      .requests()
      .some(
        (request) =>
          request.method === "DELETE" &&
          request.url === `${BASE}/mcp-servers/mcp-multi/oauth/personal`,
      ),
  );

  await app.press("id:mcp-oauth-add-mcp-multi");
  await app.waitFor("id:mcp-oauth-account-dialog");
  await app.type("id:mcp-oauth-account-label", "项目");
  await app.type("id:mcp-oauth-account-hint", "project.example.invalid");
  await app.press("id:mcp-oauth-account-save");
  await app.waitUntil(() =>
    app
      .requests()
      .some(
        (request) =>
          request.method === "POST" &&
          request.url === `${BASE}/mcp-servers/mcp-multi/oauth/start`,
      ),
  );
  const start = app
    .requests()
    .find(
      (request) =>
        request.method === "POST" &&
        request.url === `${BASE}/mcp-servers/mcp-multi/oauth/start`,
    );
  expect(JSON.parse(start?.body ?? "{}")).toEqual({
    label: "项目",
    account_hint: "project.example.invalid",
  });
});

test("可以连接、替换并断开 GitHub Token", async () => {
  let connection = {
    connected: false,
    login: null as string | null,
    display_name: null as string | null,
  };
  const app = await openIntegrations({
    [`GET ${BASE}/github/connection`]: () => ({ body: connection }),
    [`PUT ${BASE}/github/connection`]: (request) => {
      const body = JSON.parse(request.body ?? "{}");
      expect(body.token).toBe("placeholder-github-token");
      expect(body.base_url).toBe("https://ghe.example.invalid");
      connection = {
        connected: true,
        login: "octo-test",
        display_name: "Octo Test",
      };
      return { body: connection };
    },
    [`DELETE ${BASE}/github/connection`]: () => {
      connection = { connected: false, login: null, display_name: null };
      return { body: connection };
    },
  });

  await app.waitFor("id:github-token-input");
  await app.clear("id:git-base-url-input");
  await app.type("id:git-base-url-input", "https://ghe.example.invalid");
  await app.type("id:github-token-input", "placeholder-github-token");
  await app.press("id:github-connect");
  await app.waitFor("id:github-connected-account");
  expect(app.texts()).toContain("@octo-test");

  app.onDialog(() => "断开");
  await app.press("id:github-disconnect");
  await app.waitUntil(() =>
    app
      .requests()
      .some(
        (request) =>
          request.method === "DELETE" &&
          request.url === `${BASE}/github/connection`,
      ),
  );
  await app.waitFor("id:github-token-input");
});

test("可以连接并断开 GitLab Token", async () => {
  let connection = {
    connected: false,
    login: null as string | null,
    display_name: null as string | null,
  };
  const app = await openIntegrations({
    [`GET ${BASE}/gitlab/connection`]: () => ({ body: connection }),
    [`PUT ${BASE}/gitlab/connection`]: (request) => {
      const body = JSON.parse(request.body ?? "{}");
      expect(body.token).toBe("placeholder-gitlab-token");
      expect(body.base_url).toBe("https://gitlab.com");
      connection = {
        connected: true,
        login: "gitlab-test",
        display_name: "GitLab Test",
      };
      return { body: connection };
    },
    [`DELETE ${BASE}/gitlab/connection`]: () => {
      connection = { connected: false, login: null, display_name: null };
      return { body: connection };
    },
  });

  await app.press("id:git-provider-gitlab");
  await app.waitFor("id:gitlab-token-input");
  await app.type("id:gitlab-token-input", "placeholder-gitlab-token");
  await app.press("id:gitlab-connect");
  await app.waitFor("id:gitlab-connected-account");
  expect(app.texts()).toContain("@gitlab-test");

  app.onDialog(() => "断开");
  await app.press("id:gitlab-disconnect");
  await app.waitUntil(() =>
    app
      .requests()
      .some(
        (request) =>
          request.method === "DELETE" &&
          request.url === `${BASE}/gitlab/connection`,
      ),
  );
  await app.waitFor("id:gitlab-token-input");
});

test("可以创建、停用并删除 Managed MCP Hook", async () => {
  let hooks: Array<Record<string, unknown>> = [];
  const app = await openIntegrations({
    [`GET ${BASE}/hooks`]: () => ({ body: hooks }),
    [`POST ${BASE}/hooks`]: (request) => {
      const body = JSON.parse(request.body ?? "{}");
      expect(body).toMatchObject({
        name: "shell-policy",
        event: "PreToolUse",
        matcher: "^Bash$",
        handler_type: "mcp_tool",
        server_name: "scanner",
        tool_name: "scan_command",
        input_template: { command: "${tool_input.command}" },
        timeout_secs: 30,
        enabled: true,
      });
      const created = {
        id: "hook-1",
        ...body,
        created_by_user_id: "owner-1",
        created_at: "2026-01-01T00:00:00Z",
        updated_at: "2026-01-01T00:00:00Z",
      };
      hooks = [created];
      return { status: 201, body: created };
    },
    [`PUT ${BASE}/hooks/hook-1`]: (request) => {
      const body = JSON.parse(request.body ?? "{}");
      expect(body.enabled).toBe(false);
      hooks = [{ ...hooks[0], ...body, updated_at: "2026-01-02T00:00:00Z" }];
      return { body: hooks[0] };
    },
    [`DELETE ${BASE}/hooks/hook-1`]: () => {
      hooks = [];
      return { status: 204, body: {} };
    },
  });

  await app.waitFor("id:hook-name-input");
  await app.type("id:hook-name-input", "shell-policy");
  await app.type("id:hook-matcher-input", "^Bash$");
  await app.type("id:hook-server-input", "scanner");
  await app.type("id:hook-tool-input", "scan_command");
  await app.press("id:hook-create");
  await app.waitFor("id:hook-row-hook-1");
  await app.press("id:hook-toggle-hook-1");
  await app.waitUntil(() => app.texts().some((text) => text.includes("启用")));
  app.onDialog(() => "删除");
  await app.press("id:hook-delete-hook-1");
  await app.waitUntil(() => !app.shows("id:hook-row-hook-1"));
});

test("可以创建 Command Hook 并校验必填命令", async () => {
  let hooks: Array<Record<string, unknown>> = [];
  const app = await openIntegrations({
    [`GET ${BASE}/hooks`]: () => ({ body: hooks }),
    [`POST ${BASE}/hooks`]: (request) => {
      const body = JSON.parse(request.body ?? "{}");
      expect(body).toMatchObject({
        name: "prompt-audit",
        event: "UserPromptSubmit",
        handler_type: "command",
        command: "jq -e '.prompt | length > 0'",
        timeout_secs: 30,
        enabled: true,
      });
      expect(body.server_name).toBeUndefined();
      expect(body.tool_name).toBeUndefined();
      expect(body.input_template).toBeUndefined();
      const created = {
        id: "hook-command-1",
        ...body,
        server_name: null,
        tool_name: null,
        command: body.command,
        input_template: {},
        created_by_user_id: "owner-1",
        created_at: "2026-01-01T00:00:00Z",
        updated_at: "2026-01-01T00:00:00Z",
      };
      hooks = [created];
      return { status: 201, body: created };
    },
  });

  await app.waitFor("id:hook-handler-command");
  await app.press("id:hook-handler-command");
  await app.waitFor("id:hook-command-input");
  await app.type("id:hook-name-input", "prompt-audit");
  await app.press("id:hook-event-UserPromptSubmit");
  await app.press("id:hook-create");
  await app.waitFor("id:hook-message");
  expect(app.texts()).toContain("请填写命令");

  await app.type("id:hook-command-input", "jq -e '.prompt | length > 0'");
  await app.press("id:hook-create");
  await app.waitFor("id:hook-row-hook-command-1");
  expect(
    app.texts().some((text) => text.includes("command · jq -e '.prompt | length > 0'")),
  ).toBe(true);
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
