import { expect, open, test } from "nsh/test";
import type { StubRequest } from "nsh/test";

import {
  MODELS,
  PROJECT_ALPHA,
  SESSION_ALPHA,
  USAGE_SUMMARY,
} from "./src/api-fixtures";
import type { WorkspacePlugin } from "./src/api";

const BASE = "https://api.lanting.example";
const SPACE_ID = "00000000-0000-0000-0000-0000000009f1";
const USER_ID = "00000000-0000-0000-0000-0000000009f2";
const PLUGIN_ID = "00000000-0000-0000-0000-0000000009f3";

test("插件市场配置与自定义插件命令集成到输入框", async () => {
  let plugins: WorkspacePlugin[] = [];

  const app = await open("./App.tsx", {
    width: 1280,
    height: 800,
    platform: "macos",
    storage: {
      "auth.token": "test-token",
      "workspace.active_space": SPACE_ID,
    },
    network: {
      [`GET ${BASE}/auth/config`]: {
        body: { mode: "dev", features: { experimental: true } },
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
      [`GET ${BASE}/sessions/${SESSION_ALPHA.id}/messages?limit=200`]: {
        body: [],
      },
      [`GET ${BASE}/projects`]: { body: [PROJECT_ALPHA] },
      [`GET ${BASE}/models`]: { body: MODELS },
      [`GET ${BASE}/usage`]: { body: USAGE_SUMMARY },
      [`GET ${BASE}/agents`]: { body: [] },
      [`GET ${BASE}/prompts`]: { body: [] },
      [`GET ${BASE}/notifications?limit=50`]: { body: [] },
      [`GET ${BASE}/space/settings`]: {
        body: {
          allowed_models: [],
          allowed_ip_cidrs: [],
          agent_store_browsing_enabled: true,
          agent_store_publishing_enabled: true,
          default_model: null,
          workspace_instructions: "",
          retention_days: null,
          run_quota_per_day: null,
          member_run_quota_per_day: null,
          legal_hold: false,
          legal_hold_reason: "",
          legal_hold_updated_at: null,
          updated_at: "2026-01-01T00:00:00Z",
        },
      },
      [`GET ${BASE}/plugins`]: () => ({ body: plugins }),
      [`POST ${BASE}/plugins`]: (request: StubRequest) => {
        const body = JSON.parse(request.body ?? "{}") as {
          plugin_id: string;
          name: string;
          version: string;
          description: string;
          manifest_url?: string | null;
          manifest: Record<string, unknown>;
          enabled: boolean;
        };
        const created: WorkspacePlugin = {
          id: PLUGIN_ID,
          ...body,
          manifest_url: body.manifest_url ?? null,
        };
        plugins = [created];
        return { status: 201, body: created };
      },
      [`GET ${BASE}/workspace/config`]: () => ({
        body: {
          space: { id: SPACE_ID, name: "General" },
          inherit_from_parent: false,
          ancestors: [],
          allowed_models: [],
          workspace_instructions: "",
          models: MODELS,
          mcp_servers: [],
          skills: [],
          plugins,
        },
      }),
    },
  });

  await app.press("id:settings-button");
  await app.waitFor("id:settings-tab-plugins");
  await app.press("id:settings-tab-plugins");
  await app.waitFor("id:plugin-market-url");

  await app.type(
    "id:plugin-market-url",
    "https://plugins.example.invalid/latest.json",
  );
  await app.press("id:plugin-market-save");
  await app.waitFor("text:插件市场地址已保存");
  expect(JSON.parse(app.storage()["client.config"] ?? "{}").pluginMarketUrl).toBe(
    "https://plugins.example.invalid/latest.json",
  );

  await app.type("id:plugin-id-input", "team.review");
  await app.type("id:plugin-name-input", "代码评审");
  await app.clear("id:plugin-manifest-input");
  await app.type(
    "id:plugin-manifest-input",
    JSON.stringify({
      commands: [
        {
          name: "review",
          title: "评审当前内容",
          prompt: "请评审当前内容并列出风险",
        },
      ],
    }),
  );
  await app.press("id:plugin-save");
  await app.waitFor(`id:plugin-row-${PLUGIN_ID}`);

  const create = app
    .requests()
    .find(
      (request) =>
        request.method === "POST" && request.url === `${BASE}/plugins`,
    );
  expect(JSON.parse(create?.body ?? "{}").manifest.commands[0].prompt).toBe(
    "请评审当前内容并列出风险",
  );
  await app.waitUntil(
    () =>
      app
        .requests()
        .filter(
          (request) =>
            request.method === "GET" &&
            request.url === `${BASE}/workspace/config`,
        ).length >= 2,
  );

  await app.press("id:settings-close");
  await app.press("id:composer-tools-toggle");
  await app.waitFor("id:composer-plugin-command-team.review:review");
  await app.press("id:composer-plugin-command-team.review:review");
  expect(app.value("id:message-input")).toBe("请评审当前内容并列出风险");
});
