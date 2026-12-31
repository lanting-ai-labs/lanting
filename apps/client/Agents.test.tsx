import { expect, open, test } from "nsh/test";
import type { StubRequest, StubResponse } from "nsh/test";

import { MODELS, PROJECT_ALPHA, SESSION_ALPHA, USAGE_SUMMARY } from "./src/api-fixtures";
import type { Agent, AuthConfig, Me } from "./src/api";

const BASE = "https://api.lanting.example";
const SPACE_ID = "00000000-0000-0000-0000-0000000001d1";
const USER_ID = "00000000-0000-0000-0000-0000000001d2";
const AGENT_ID = "00000000-0000-0000-0000-0000000001e1";

type Routes = Record<
  string,
  StubResponse | ((request: StubRequest) => StubResponse | Promise<StubResponse>)
>;

const AUTH_CONFIG: AuthConfig = {
  mode: "dev",
  features: { experimental: true },
};

const ME: Me = {
  user_id: USER_ID,
  email: "member@example.invalid",
  display_name: "Member",
  tenant_id: "00000000-0000-0000-0000-0000000001d0",
  memberships: [{ space_id: SPACE_ID, space_name: "General", role: "owner" }],
  preferences: {},
};

const AGENT: Agent = {
  id: AGENT_ID,
  name: "researcher",
  role: "Research analyst",
  description: "Research helper",
  system_prompt: "be concise",
  model: "mock-model",
  tools: ["search_knowledge"],
  skills: [],
  mcp_server_ids: [],
  budget: { max_steps: 4 },
  conversation_starters: ["Summarize the latest report"],
  knowledge_collection_ids: ["00000000-0000-0000-0000-0000000001c1"],
  actions: [],
  version: 1,
  enabled: true,
  visibility: "team",
  created_by_user_id: USER_ID,
  created_at: "2023-11-14T22:13:20Z",
  updated_at: "2023-11-14T22:13:20Z",
};

function openAgents(overrides: Routes = {}) {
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
      [`GET ${BASE}/me`]: { body: ME },
      [`GET ${BASE}/sessions`]: { body: [SESSION_ALPHA] },
      [`GET ${BASE}/sessions/${SESSION_ALPHA.id}/messages?limit=200`]: { body: [] },
      [`GET ${BASE}/projects`]: { body: [PROJECT_ALPHA] },
      [`GET ${BASE}/models`]: { body: MODELS },
      [`GET ${BASE}/usage`]: { body: USAGE_SUMMARY },
      [`GET ${BASE}/credentials`]: { body: [] },
      [`GET ${BASE}/agents`]: { body: [AGENT] },
      [`GET ${BASE}/agent-templates`]: { body: [] },
      [`GET ${BASE}/agent-store/policy`]: {
        body: { browsing_enabled: true, publishing_enabled: true },
      },
      [`GET ${BASE}/agent-store`]: { body: [] },
      [`GET ${BASE}/collections`]: {
        body: [
          {
            id: "00000000-0000-0000-0000-0000000001c1",
            name: "Research",
            created_at: "2023-11-14T22:13:20Z",
          },
        ],
      },
      ...overrides,
    },
  });
}

test("编辑 Agent 后列表与请求体更新", async () => {
  const app = await openAgents({
    [`PATCH ${BASE}/agents/${AGENT_ID}`]: (request) => {
      const body = JSON.parse(request.body ?? "{}") as Partial<Agent>;
      return {
        body: {
          ...AGENT,
          ...body,
          updated_at: "2023-11-14T22:14:20Z",
        },
      };
    },
  });

  await app.press("id:settings-button");
  await app.waitFor("id:settings-tab-agents");
  await app.press("id:settings-tab-agents");
  await app.waitFor(`id:agent-row-${AGENT_ID}`);
  await app.press(`id:agent-edit-${AGENT_ID}`);

  await app.clear("id:agent-name-input");
  await app.type("id:agent-name-input", "analyst");
  await app.clear("id:agent-description-input");
  await app.type("id:agent-description-input", "Analyzes datasets");
  await app.clear("id:agent-prompt-input");
  await app.type("id:agent-prompt-input", "be brief");
  await app.clear("id:agent-starters-input");
  await app.type("id:agent-starters-input", "Analyze this dataset");
  await app.press("id:agent-create");
  await app.waitFor("text:analyst");

  const patch = app
    .requests()
    .find(
      (request) =>
        request.method === "PATCH" && request.url === `${BASE}/agents/${AGENT_ID}`,
    );
  const body = JSON.parse(patch?.body ?? "{}") as Partial<Agent>;
  expect(body.name).toBe("analyst");
  expect(body.description).toBe("Analyzes datasets");
  expect(body.system_prompt).toBe("be brief");
  expect(body.conversation_starters).toEqual(["Analyze this dataset"]);
  expect(body.knowledge_collection_ids).toEqual([
    "00000000-0000-0000-0000-0000000001c1",
  ]);
  expect(body.enabled).toBe(true);
});

test("可以根据自然语言描述生成并保存 Agent 草稿", async () => {
  const app = await openAgents({
    [`POST ${BASE}/agent-builder/draft`]: (request) => {
      const body = JSON.parse(request.body ?? "{}") as {
        description?: string;
        model?: string;
      };
      return {
        body: {
          name: "Paper Scout",
          description: body.description ?? "",
          system_prompt: "Find reliable papers and cite every claim.",
          conversation_starters: [
            "Find recent papers",
            "Summarize this paper",
          ],
          model: body.model ?? "mock-model",
        },
      };
    },
    [`POST ${BASE}/agents`]: (request) => {
      const body = JSON.parse(request.body ?? "{}") as Partial<Agent>;
      return {
        status: 201,
        body: {
          ...AGENT,
          ...body,
          id: "00000000-0000-0000-0000-0000000001e9",
          version: 1,
          created_at: "2023-11-14T22:14:20Z",
          updated_at: "2023-11-14T22:14:20Z",
        },
      };
    },
  });

  await app.press("id:settings-button");
  await app.waitFor("id:settings-tab-agents");
  await app.press("id:settings-tab-agents");
  await app.waitFor("id:agent-create-new");
  await app.press("id:agent-create-new");
  await app.waitFor("id:agent-builder-idea");
  await app.type(
    "id:agent-builder-idea",
    "帮助研究员查找并总结论文",
  );
  await app.press("id:agent-builder-draft");
  await app.waitFor("id:agent-builder-message");
  expect(app.value("id:agent-name-input")).toBe("Paper Scout");
  expect(app.value("id:agent-prompt-input")).toBe(
    "Find reliable papers and cite every claim.",
  );

  await app.press("id:agent-create");
  await app.waitUntil(() =>
    app
      .requests()
      .some((request) => request.method === "POST" && request.url === `${BASE}/agents`),
  );
  const request = app
    .requests()
    .find((item) => item.method === "POST" && item.url === `${BASE}/agents`);
  const body = JSON.parse(request?.body ?? "{}") as Partial<Agent>;
  expect(body.name).toBe("Paper Scout");
  expect(body.description).toBe("帮助研究员查找并总结论文");
  expect(body.system_prompt).toBe(
    "Find reliable papers and cite every claim.",
  );
  expect(body.conversation_starters).toEqual([
    "Find recent papers",
    "Summarize this paper",
  ]);
});

test("可以配置角色、MCP、Skill，并将私有 Agent 共享到团队", async () => {
  const createdId = "00000000-0000-0000-0000-0000000001e8";
  const mcpId = "00000000-0000-0000-0000-0000000002a1";
  const skillId = "00000000-0000-0000-0000-0000000002a2";
  let created: Agent | null = null;
  const app = await openAgents({
    [`GET ${BASE}/mcp-servers`]: {
      body: [
        {
          id: mcpId,
          name: "Docs",
          transport: "http",
          endpoint: "https://mcp.example.invalid",
          has_bearer: false,
          oauth_enabled: false,
          oauth_connected: false,
          oauth_connections: [],
          allowed_tools: [],
          approval_policy: "ask",
          enabled: true,
        },
      ],
    },
    [`GET ${BASE}/skills`]: {
      body: [
        {
          id: skillId,
          name: "Paper Reader",
          description: "Extract claims and citations",
          version: "1.0.0",
          body: "# Paper Reader",
          scripts: [],
          assets: [],
          enabled: true,
        },
      ],
    },
    [`POST ${BASE}/agents`]: (request) => {
      const body = JSON.parse(request.body ?? "{}") as Partial<Agent>;
      created = {
        ...AGENT,
        ...body,
        id: createdId,
        version: 1,
        created_by_user_id: USER_ID,
        visibility: body.visibility ?? "private",
      };
      return { status: 201, body: created };
    },
    [`PATCH ${BASE}/agents/${createdId}`]: (request) => {
      const body = JSON.parse(request.body ?? "{}") as Partial<Agent>;
      created = { ...(created as Agent), ...body };
      return { body: created };
    },
  });

  await app.press("id:settings-button");
  await app.waitFor("id:settings-tab-agents");
  await app.press("id:settings-tab-agents");
  await app.press("id:agent-create-new");
  await app.type("id:agent-role-input", "论文研究员");
  await app.type("id:agent-name-input", "Paper Reviewer");
  await app.type("id:agent-description-input", "Reads papers with citations");
  await app.type("id:agent-prompt-input", "Always cite evidence.");
  await app.press(`id:agent-mcp-${mcpId}`);
  await app.press(`id:agent-skill-${skillId}`);
  await app.press("id:agent-create");

  await app.waitUntil(() =>
    app
      .requests()
      .some((request) => request.method === "POST" && request.url === `${BASE}/agents`),
  );
  const createRequest = app
    .requests()
    .find((request) => request.method === "POST" && request.url === `${BASE}/agents`);
  const createBody = JSON.parse(createRequest?.body ?? "{}") as Partial<Agent>;
  expect(createBody.role).toBe("论文研究员");
  expect(createBody.mcp_server_ids).toEqual([mcpId]);
  expect(createBody.skills).toEqual(["Paper Reader"]);
  expect(createBody.visibility).toBe("private");

  await app.waitFor(`id:agent-row-${createdId}`);
  await app.waitFor(`id:agent-share-team-${createdId}`);
  await app.press(`id:agent-share-team-${createdId}`);
  await app.waitUntil(() =>
    app
      .requests()
      .some(
        (request) =>
          request.method === "PATCH" &&
          request.url === `${BASE}/agents/${createdId}`,
      ),
  );
  const shareRequest = app
    .requests()
    .find(
      (request) =>
        request.method === "PATCH" &&
        request.url === `${BASE}/agents/${createdId}`,
    );
  expect(JSON.parse(shareRequest?.body ?? "{}").visibility).toBe("team");
  await app.waitFor("text:Paper Reviewer 已共享到团队");
});

test("可以从 OpenAPI 导入并保存带鉴权的 Agent Actions", async () => {
  const importedAction = {
    name: "lookupUser",
    description: "Look up a user",
    method: "GET",
    url: "https://api.example.invalid/users/{id}",
    parameters: [
      {
        name: "id",
        location: "path",
        required: true,
        schema: { type: "string" },
      },
    ],
    auth_type: "none",
  };
  const app = await openAgents({
    [`POST ${BASE}/agent-actions/openapi`]: {
      body: [importedAction],
    },
    [`POST ${BASE}/agents`]: (request) => {
      const body = JSON.parse(request.body ?? "{}");
      return {
        status: 201,
        body: {
          ...AGENT,
          ...body,
          id: "00000000-0000-0000-0000-0000000001e3",
          actions: [
            {
              ...importedAction,
              auth_type: "bearer",
              has_auth_secret: true,
            },
          ],
        },
      };
    },
  });

  await app.press("id:settings-button");
  await app.waitFor("id:settings-tab-agents");
  await app.press("id:settings-tab-agents");
  await app.press("id:agent-create-new");
  await app.press("id:agent-advanced-toggle");
  await app.type(
    "id:agent-openapi-input",
    '{"openapi":"3.0.0","paths":{}}',
  );
  await app.press("id:agent-openapi-import");
  await app.waitFor("text:GET · lookupUser");
  await app.press("id:agent-action-auth-type");
  await app.type("id:agent-action-auth-secret", "placeholder-secret");
  await app.type("id:agent-name-input", "api-agent");
  await app.press("id:agent-create");
  await app.waitUntil(() =>
    app
      .requests()
      .some(
        (request) =>
          request.method === "POST" && request.url === `${BASE}/agents`,
      ),
  );
  const create = app
    .requests()
    .find(
      (request) =>
        request.method === "POST" && request.url === `${BASE}/agents`,
    );
  const body = JSON.parse(create?.body ?? "{}");
  expect(body.actions[0].name).toBe("lookupUser");
  expect(body.actions[0].auth_type).toBe("bearer");
  expect(body.actions[0].auth_secret).toBe("placeholder-secret");
});

test("可以导入 OpenAPI YAML 并发送给解析接口", async () => {
  const yaml = [
    "openapi: 3.0.3",
    "servers:",
    "  - url: https://api.example.invalid/v1",
    "paths:",
    "  /users:",
    "    get:",
    "      operationId: listUsers",
  ].join("\n");
  const app = await openAgents({
    [`POST ${BASE}/agent-actions/openapi`]: {
      body: [
        {
          name: "listUsers",
          description: "List users",
          method: "GET",
          url: "https://api.example.invalid/v1/users",
          parameters: [],
          auth_type: "none",
        },
      ],
    },
  });

  await app.press("id:settings-button");
  await app.waitFor("id:settings-tab-agents");
  await app.press("id:settings-tab-agents");
  await app.press("id:agent-create-new");
  await app.press("id:agent-advanced-toggle");
  await app.type("id:agent-openapi-input", yaml);
  await app.press("id:agent-openapi-import");
  await app.waitFor("text:GET · listUsers");
  const request = app
    .requests()
    .find(
      (item) =>
        item.method === "POST" &&
        item.url === `${BASE}/agent-actions/openapi`,
    );
  const body = JSON.parse(request?.body ?? "{}");
  expect(body.openapi).toBe(yaml);
});

test("可以配置并保存 OAuth 2.1 Agent Actions", async () => {
  const importedAction = {
    name: "oauthLookup",
    description: "Look up a user",
    method: "GET",
    url: "https://api.example.invalid/users",
    parameters: [],
    auth_type: "none",
  };
  const app = await openAgents({
    [`POST ${BASE}/agent-actions/openapi`]: { body: [importedAction] },
    [`POST ${BASE}/agents`]: (request) => {
      const body = JSON.parse(request.body ?? "{}");
      return {
        status: 201,
        body: {
          ...AGENT,
          ...body,
          id: "00000000-0000-0000-0000-0000000001e4",
          actions: [
            {
              ...importedAction,
              auth_type: "oauth",
              has_auth_secret: false,
              has_oauth_client_secret: true,
              oauth_authorization_url:
                "https://auth.example.invalid/authorize",
              oauth_token_url: "https://auth.example.invalid/token",
              oauth_client_id: "client-123",
              oauth_scopes: ["read", "write"],
              oauth_token_exchange_method: "default",
              oauth_connected: false,
            },
          ],
        },
      };
    },
  });

  await app.press("id:settings-button");
  await app.waitFor("id:settings-tab-agents");
  await app.press("id:settings-tab-agents");
  await app.press("id:agent-create-new");
  await app.press("id:agent-advanced-toggle");
  await app.type(
    "id:agent-openapi-input",
    '{"openapi":"3.0.0","paths":{}}',
  );
  await app.press("id:agent-openapi-import");
  await app.waitFor("text:GET · oauthLookup");
  await app.press("id:agent-action-auth-type");
  await app.press("id:agent-action-auth-type");
  await app.press("id:agent-action-auth-type");
  await app.waitFor("id:agent-action-oauth-authorization-url");
  await app.type(
    "id:agent-action-oauth-authorization-url",
    "https://auth.example.invalid/authorize",
  );
  await app.type(
    "id:agent-action-oauth-token-url",
    "https://auth.example.invalid/token",
  );
  await app.type("id:agent-action-oauth-client-id", "client-123");
  await app.type("id:agent-action-oauth-client-secret", "client-secret");
  await app.type("id:agent-action-oauth-scopes", "read write");
  await app.type("id:agent-name-input", "oauth-agent");
  await app.press("id:agent-create");
  await app.waitUntil(() =>
    app
      .requests()
      .some(
        (request) =>
          request.method === "POST" && request.url === `${BASE}/agents`,
      ),
  );
  const create = app
    .requests()
    .find(
      (request) =>
        request.method === "POST" && request.url === `${BASE}/agents`,
    );
  const body = JSON.parse(create?.body ?? "{}");
  expect(body.actions[0].auth_type).toBe("oauth");
  expect(body.actions[0].oauth_authorization_url).toBe(
    "https://auth.example.invalid/authorize",
  );
  expect(body.actions[0].oauth_token_url).toBe(
    "https://auth.example.invalid/token",
  );
  expect(body.actions[0].oauth_client_id).toBe("client-123");
  expect(body.actions[0].oauth_client_secret).toBe("client-secret");
  expect(body.actions[0].oauth_scopes).toEqual(["read", "write"]);
});

test("Agent OAuth Action 会打开授权地址并显示当前账号状态", async () => {
  const action = {
    name: "oauthLookup",
    description: "Look up a user",
    method: "GET",
    url: "https://api.example.invalid/users",
    parameters: [],
    auth_type: "oauth",
    has_auth_secret: false,
    has_oauth_client_secret: true,
    oauth_authorization_url: "https://auth.example.invalid/authorize",
    oauth_token_url: "https://auth.example.invalid/token",
    oauth_client_id: "client-123",
    oauth_scopes: ["read"],
    oauth_token_exchange_method: "default",
    oauth_connected: false,
  };
  const app = await openAgents({
    [`GET ${BASE}/agents`]: {
      body: [{ ...AGENT, actions: [action] }],
    },
    [`POST ${BASE}/agents/${AGENT_ID}/actions/oauthLookup/oauth/start`]: {
      body: {
        authorization_url:
          "https://auth.example.invalid/authorize?state=agent-state",
        expires_at: "2026-01-01T00:00:00Z",
      },
    },
  });

  await app.press("id:settings-button");
  await app.waitFor("id:settings-tab-agents");
  await app.press("id:settings-tab-agents");
  await app.press(
    `id:agent-action-oauth-connect-${AGENT_ID}-oauthLookup`,
  );
  await app.waitUntil(() =>
    app
      .openedUrls()
      .some((url) => url.startsWith("https://auth.example.invalid/authorize")),
  );
  await app.waitFor(
    `id:agent-action-oauth-status-${AGENT_ID}-oauthLookup`,
  );
});

test("可以断开当前账号的 Agent Action OAuth", async () => {
  const connected = {
    ...AGENT,
    actions: [
      {
        name: "oauthLookup",
        description: "Look up a user",
        method: "GET",
        url: "https://api.example.invalid/users",
        parameters: [],
        auth_type: "oauth",
        has_auth_secret: false,
        has_oauth_client_secret: true,
        oauth_authorization_url: "https://auth.example.invalid/authorize",
        oauth_token_url: "https://auth.example.invalid/token",
        oauth_client_id: "client-123",
        oauth_scopes: ["read"],
        oauth_token_exchange_method: "default",
        oauth_connected: true,
      },
    ],
  };
  const app = await openAgents({
    [`GET ${BASE}/agents`]: { body: [connected] },
    [`DELETE ${BASE}/agents/${AGENT_ID}/actions/oauthLookup/oauth`]: {
      body: {
        ...connected,
        actions: [{ ...connected.actions[0], oauth_connected: false }],
      },
    },
  });

  await app.press("id:settings-button");
  await app.waitFor("id:settings-tab-agents");
  await app.press("id:settings-tab-agents");
  await app.waitFor(
    `id:agent-action-oauth-disconnect-${AGENT_ID}-oauthLookup`,
  );
  await app.press(
    `id:agent-action-oauth-disconnect-${AGENT_ID}-oauthLookup`,
  );
  await app.waitUntil(() =>
    app
      .requests()
      .some(
        (request) =>
          request.method === "DELETE" &&
          request.url ===
            `${BASE}/agents/${AGENT_ID}/actions/oauthLookup/oauth`,
      ),
  );
  await app.waitUntil(() =>
    app
      .texts()
      .some((text) => text.includes("OAuth · oauthLookup · 当前账号未连接")),
  );
});

test("Agent Store 支持搜索、切换排序并安装 Agent", async () => {
  const listingId = "00000000-0000-0000-0000-0000000001f2";
  let listing = {
    id: listingId,
    name: "Paper Scout",
    description: "Finds and summarizes research papers",
    creator_name: "Ada",
    creator_website: "https://ada.example.invalid",
    creator_domain: "ada.example.invalid",
    creator_domain_verified: true,
    category: "research",
    tags: ["papers", "analysis"],
    model: "mock-model",
    tools: ["search_knowledge"],
    skills: [],
    conversation_starters: ["Find recent papers"],
    actions: [],
    version: 1,
    install_count: 3,
    run_count: 7,
    published: true,
    installed: false,
    favorited: false,
    published_at: "2023-11-14T22:13:20Z",
    updated_at: "2023-11-14T22:13:20Z",
  };
  const app = await openAgents({
    [`GET ${BASE}/agent-store`]: () => ({ body: [listing] }),
    [`GET ${BASE}/agent-store?q=research&sort=newest`]: () => ({
      body: [listing],
    }),
    [`POST ${BASE}/agent-store/${listingId}/install`]: () => {
      listing = { ...listing, installed: true, install_count: 4 };
      return {
        status: 201,
        body: {
          ...AGENT,
          id: "00000000-0000-0000-0000-0000000001f3",
          name: "Paper Scout",
        },
      };
    },
    [`PUT ${BASE}/agent-store/${listingId}/favorite`]: () => {
      listing = { ...listing, favorited: true };
      return { body: { favorited: true } };
    },
  });

  await app.press("id:settings-button");
  await app.waitFor("id:settings-tab-agents");
  await app.press("id:settings-tab-agents");
  await app.press("id:settings-agent-tab-market");
  await app.waitFor("text:Paper Scout");
  await app.type("id:agent-store-search", "research");
  await app.press("id:agent-store-sort");
  await app.press("id:agent-store-search-button");
  await app.waitUntil(() =>
    app
      .requests()
      .some(
        (request) =>
          request.method === "GET" &&
          request.url === `${BASE}/agent-store?q=research&sort=newest`,
      ),
  );
  await app.press(`id:agent-store-favorite-${listingId}`);
  await app.waitUntil(() =>
    app
      .requests()
      .some(
        (request) =>
          request.method === "PUT" &&
          request.url === `${BASE}/agent-store/${listingId}/favorite`,
      ),
  );
  await app.waitFor("text:已收藏 Paper Scout");
  await app.press(`id:agent-store-install-${listingId}`);
  await app.waitUntil(() =>
    app
      .requests()
      .some(
        (request) =>
          request.method === "POST" &&
          request.url === `${BASE}/agent-store/${listingId}/install`,
      ),
  );
  await app.waitFor("text:已安装 Paper Scout");
  expect(app.texts().some((text) => text.includes("已验证"))).toBe(true);
  const publicUrl = `${BASE}/agent-store/${listingId}/public`;
  await app.press(`id:agent-store-copy-${listingId}`);
  expect(Boolean(app.clipboard()?.includes(publicUrl))).toBe(true);
  await app.press(`id:agent-store-open-${listingId}`);
  expect(app.openedUrls()).toContain(publicUrl);
  await app.press("id:settings-agent-tab-team");
  await app.waitFor("id:agent-row-00000000-0000-0000-0000-0000000001f3");
});

test("工作区禁用 Agent Store 时隐藏浏览与发布入口", async () => {
  const app = await openAgents({
    [`GET ${BASE}/agent-store/policy`]: {
      body: { browsing_enabled: false, publishing_enabled: false },
    },
  });

  await app.press("id:settings-button");
  await app.waitFor("id:settings-tab-agents");
  await app.press("id:settings-tab-agents");
  await app.waitFor(`id:agent-row-${AGENT_ID}`);
  expect(app.shows("id:agent-store-search")).toBe(false);
  expect(app.shows(`id:agent-store-manage-${AGENT_ID}`)).toBe(false);
  expect(
    app
      .requests()
      .some((request) => request.url === `${BASE}/agent-store`),
  ).toBe(false);
});

test("可以把 Agent 发布到 Agent Store 并下架", async () => {
  const listingId = "00000000-0000-0000-0000-0000000001f4";
  let published = false;
  const listing = {
    id: listingId,
    name: AGENT.name,
    description: AGENT.description,
    creator_name: "Member",
    creator_website: null,
    creator_domain: null,
    creator_domain_verified: false,
    category: "other",
    tags: ["analysis", "papers"],
    model: AGENT.model,
    tools: AGENT.tools,
    skills: AGENT.skills,
    conversation_starters: AGENT.conversation_starters,
    actions: [],
    version: AGENT.version,
    install_count: 0,
    run_count: 0,
    published,
    installed: false,
    favorited: false,
    published_at: "2023-11-14T22:13:20Z",
    updated_at: "2023-11-14T22:13:20Z",
  };
  const app = await openAgents({
    [`GET ${BASE}/agents/${AGENT_ID}/store`]: {
      body: published ? listing : null,
    },
    [`GET ${BASE}/agent-store?sort=popular`]: () => ({
      body: published ? [{ ...listing, published: true }] : [],
    }),
    [`PUT ${BASE}/agents/${AGENT_ID}/store`]: (request) => {
      const body = JSON.parse(request.body ?? "{}");
      published = true;
      return {
        body: {
          ...listing,
          category: body.category,
          tags: body.tags,
          published: true,
        },
      };
    },
    [`GET ${BASE}/agents/${AGENT_ID}/store/analytics?days=7`]: {
      body: {
        listing_id: listingId,
        installs_total: 2,
        runs_total: 5,
        days: 7,
        daily: [
          { day: "2023-11-14", installs: 1, runs: 2 },
          { day: "2023-11-15", installs: 1, runs: 3 },
        ],
      },
    },
    [`DELETE ${BASE}/agents/${AGENT_ID}/store`]: () => {
      published = false;
      return { body: { ...listing, published: false } };
    },
  });

  await app.press("id:settings-button");
  await app.waitFor("id:settings-tab-agents");
  await app.press("id:settings-tab-agents");
  await app.press(`id:agent-store-manage-${AGENT_ID}`);
  await app.waitFor("id:agent-store-editor-tags");
  await app.type("id:agent-store-editor-tags", "analysis, papers");
  await app.press("id:agent-store-publish");
  await app.waitUntil(() =>
    app
      .requests()
      .some(
        (request) =>
          request.method === "PUT" &&
          request.url === `${BASE}/agents/${AGENT_ID}/store`,
      ),
  );
  const publishRequest = app
    .requests()
    .find(
      (request) =>
        request.method === "PUT" &&
        request.url === `${BASE}/agents/${AGENT_ID}/store`,
    );
  const publishBody = JSON.parse(publishRequest?.body ?? "{}");
  expect(publishBody.category).toBe("other");
  expect(publishBody.tags).toEqual(["analysis", "papers"]);
  await app.waitFor("id:agent-store-analytics-total");
  expect(
    app.texts().some((text) => text.includes("累计 2 次安装 · 5 次运行")),
  ).toBe(true);
  await app.waitFor("id:agent-store-unpublish");
  await app.press("id:agent-store-unpublish");
  await app.waitUntil(() =>
    app
      .requests()
      .some(
        (request) =>
          request.method === "DELETE" &&
          request.url === `${BASE}/agents/${AGENT_ID}/store`,
      ),
  );
});

test("可以查看 Agent 版本历史并恢复旧版本", async () => {
  const app = await openAgents({
    [`GET ${BASE}/agents/${AGENT_ID}/versions`]: {
      body: [
        { ...AGENT, version: 2, name: "analyst" },
        { ...AGENT, version: 1 },
      ],
    },
    [`POST ${BASE}/agents/${AGENT_ID}/versions/1/restore`]: {
      body: { ...AGENT, version: 3, name: "researcher" },
    },
  });

  await app.press("id:settings-button");
  await app.waitFor("id:settings-tab-agents");
  await app.press("id:settings-tab-agents");
  await app.waitFor(`id:agent-versions-${AGENT_ID}`);
  await app.press(`id:agent-versions-${AGENT_ID}`);
  await app.waitFor(`id:agent-restore-${AGENT_ID}-1`);
  await app.press(`id:agent-restore-${AGENT_ID}-1`);
  await app.waitUntil(() =>
    app
      .requests()
      .some(
        (request) =>
          request.method === "POST" &&
          request.url ===
            `${BASE}/agents/${AGENT_ID}/versions/1/restore`,
      ),
  );
  await app.waitFor("text:mock-model · v3");
});

test("可以生成、复制并撤销 Agent 分享链接", async () => {
  const shareId = "00000000-0000-0000-0000-0000000001f1";
  const token = "a".repeat(64);
  let shares: Array<{
    id: string;
    agent_id: string;
    created_at: string;
    revoked_at?: string | null;
  }> = [];
  const app = await openAgents({
    [`GET ${BASE}/agents/${AGENT_ID}/shares`]: () => ({ body: shares }),
    [`POST ${BASE}/agents/${AGENT_ID}/shares`]: () => {
      const share = {
        id: shareId,
        agent_id: AGENT_ID,
        created_at: "2023-11-14T22:13:20Z",
      };
      shares = [share];
      return {
        status: 201,
        body: { share, token, path: `/agent-shares/${token}` },
      };
    },
    [`DELETE ${BASE}/agent-shares/${shareId}`]: () => {
      shares = shares.map((share) => ({
        ...share,
        revoked_at: "2023-11-14T22:14:20Z",
      }));
      return { body: shares[0] };
    },
  });

  await app.press("id:settings-button");
  await app.waitFor("id:settings-tab-agents");
  await app.press("id:settings-tab-agents");
  await app.waitFor(`id:agent-share-${AGENT_ID}`);
  await app.press(`id:agent-share-${AGENT_ID}`);
  await app.waitFor("id:agent-share-create");
  await app.press("id:agent-share-create");
  await app.waitFor("id:agent-share-link");
  expect(app.texts()).toContain(`/agent-shares/${token}`);
  await app.press("id:agent-share-copy");
  app.onDialog(() => "撤销");
  await app.press(`id:agent-share-revoke-${shareId}`);
  await app.waitFor("text:已撤销");
});

test("可以通过分享 token 安装 Agent", async () => {
  const token = "b".repeat(64);
  const app = await openAgents({
    [`POST ${BASE}/agent-shares/${token}/install`]: {
      status: 201,
      body: {
        ...AGENT,
        id: "00000000-0000-0000-0000-0000000001e2",
        name: "Imported Researcher",
        version: 1,
      },
    },
  });

  await app.press("id:settings-button");
  await app.waitFor("id:settings-tab-agents");
  await app.press("id:settings-tab-agents");
  await app.press("id:settings-agent-tab-mine");
  await app.waitFor("id:agent-install-token");
  await app.type("id:agent-install-token", token);
  await app.press("id:agent-install");
  await app.waitFor("text:Imported Researcher");
  expect(
    app
      .requests()
      .some(
        (request) =>
          request.method === "POST" &&
          request.url === `${BASE}/agent-shares/${token}/install`,
      ),
  ).toBe(true);
});
