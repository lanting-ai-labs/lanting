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
  expect(body.allowed_tools).toEqual(["search", "fetch"]);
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
