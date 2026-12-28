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
  description: "Research helper",
  system_prompt: "be concise",
  model: "mock-model",
  tools: ["search_knowledge"],
  skills: [],
  budget: { max_steps: 4 },
  conversation_starters: ["Summarize the latest report"],
  knowledge_collection_ids: ["00000000-0000-0000-0000-0000000001c1"],
  version: 1,
  enabled: true,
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
