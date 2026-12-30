import { expect, open, test } from "nsh/test";
import type { StubRequest, StubResponse } from "nsh/test";

import {
  MODELS,
  PROJECT_ALPHA,
  SESSION_ALPHA,
  USAGE_SUMMARY,
} from "./src/api-fixtures";
import type { Agent, ScheduledTask } from "./src/api";

const BASE = "https://api.lanting.example";
const SPACE_ID = "00000000-0000-0000-0000-0000000009f1";
const USER_ID = "00000000-0000-0000-0000-0000000009f2";
const AGENT_ID = "00000000-0000-0000-0000-0000000007a1";
const CONNECTOR_ID = "00000000-0000-0000-0000-0000000007b1";
const WEBHOOK_TOKEN = "a".repeat(64);

type Routes = Record<
  string,
  StubResponse | ((request: StubRequest) => StubResponse | Promise<StubResponse>)
>;

const AGENT: Agent = {
  id: AGENT_ID,
  name: "Issue Triage",
  description: "Triage incoming issues",
  system_prompt: "Summarize each issue and suggest an owner.",
  model: "openai:gpt-4o",
  tools: ["browser"],
  skills: [],
  budget: {},
  conversation_starters: [],
  knowledge_collection_ids: [],
  actions: [],
  version: 1,
  enabled: true,
};

function baseRoutes(overrides: Routes = {}): Routes {
  return {
    [`GET ${BASE}/auth/config`]: {
      body: {
        mode: "password",
        password_login: true,
        features: { experimental: true },
      },
    },
    [`GET ${BASE}/me`]: {
      body: {
        user_id: USER_ID,
        email: "owner@example.invalid",
        display_name: "Owner",
        tenant_id: "00000000-0000-0000-0000-0000000009f0",
        memberships: [
          { space_id: SPACE_ID, space_name: "General", role: "owner" },
        ],
        preferences: {},
      },
    },
    [`GET ${BASE}/sessions`]: { body: [SESSION_ALPHA] },
    [`GET ${BASE}/projects`]: { body: [PROJECT_ALPHA] },
    [`GET ${BASE}/models`]: { body: MODELS },
    [`GET ${BASE}/usage`]: { body: USAGE_SUMMARY },
    [`GET ${BASE}/notifications?limit=50`]: { body: [] },
    [`GET ${BASE}/credentials`]: { body: [] },
    [`GET ${BASE}/providers`]: {
      body: [
        { id: "openai", name: "OpenAI" },
        { id: "anthropic", name: "Anthropic" },
        { id: "gemini", name: "Gemini" },
        { id: "openai-compat", name: "OpenAI-compatible" },
      ],
    },
    [`GET ${BASE}/model-configs`]: { body: [] },
    [`GET ${BASE}/connectors`]: { body: [] },
    [`GET ${BASE}/agents`]: { body: [AGENT] },
    ...overrides,
  };
}

test("连接器配置可以绑定 Agent 并生成一次性 Webhook 地址", async () => {
  let submitted: Record<string, unknown> | null = null;
  const app = await open("./App.tsx", {
    width: 1280,
    height: 800,
    platform: "macos",
    storage: {
      "auth.token": "test-token",
      "workspace.active_space": SPACE_ID,
    },
    network: baseRoutes({
      [`POST ${BASE}/connectors`]: (request) => {
        submitted = JSON.parse(request.body ?? "{}") as Record<string, unknown>;
        const connector: ScheduledTask = {
          id: CONNECTOR_ID,
          name: String(submitted.name),
          prompt: String(submitted.prompt),
          agent_id: String(submitted.agent_id),
          model: null,
          source_kind: "connector",
          schedule_kind: "webhook",
          timezone: "UTC",
          weekdays: [],
          enabled: true,
          webhook_configured: true,
          created_at: "2026-01-01T00:00:00Z",
          updated_at: "2026-01-01T00:00:00Z",
        };
        return {
          status: 201,
          body: {
            connector,
            webhook: {
              webhook: {
                task_id: CONNECTOR_ID,
                configured: true,
                created_at: "2026-01-01T00:00:00Z",
              },
              token: WEBHOOK_TOKEN,
              path: `/connector-webhooks/${WEBHOOK_TOKEN}`,
            },
          },
        };
      },
    }),
  });

  await app.press("id:settings-button");
  await app.waitFor("id:settings-tab-connectors");
  await app.press("id:settings-tab-connectors");
  await app.waitFor("id:connectors-panel");
  await app.press("id:connector-new");
  await app.waitFor("id:connector-name-input");
  await app.type("id:connector-name-input", "GitHub Issue");
  await app.press("id:connector-agent-select");
  await app.waitFor("text:Issue Triage");
  await app.press("text:Issue Triage");
  await app.type(
    "id:connector-prompt-input",
    "Triage this payload: {{payload}}",
  );
  await app.press("id:connector-save");

  await app.waitFor(`id:connector-row-${CONNECTOR_ID}`);
  await app.waitFor("id:connector-webhook-url");
  expect(app.texts()).toContain("连接器已创建，请保存 Webhook URL");
  expect(app.texts().some((text) => text.includes("Issue Triage"))).toBe(true);
  expect(
    app
      .texts()
      .some((text) => text.includes(`/connector-webhooks/${WEBHOOK_TOKEN}`)),
  ).toBe(true);
  expect(submitted).toEqual({
    name: "GitHub Issue",
    prompt: "Triage this payload: {{payload}}",
    agent_id: AGENT_ID,
    model: null,
    enabled: true,
  });
});
