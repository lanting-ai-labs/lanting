import { expect, open, test } from "nsh/test";

import { MODELS, USAGE_SUMMARY } from "./src/api-fixtures";

const BASE = "https://lanting.example.test";
const USER_ID = "00000000-0000-0000-0000-0000000009a1";
const SPACE_ID = "00000000-0000-0000-0000-0000000009a2";
const TENANT_ID = "00000000-0000-0000-0000-0000000009a0";
const ACCESS_TOKEN = "lanting_session_test";

test("运行时服务端配置驱动首次登录改密与工作区初始化", async () => {
  let onboarding: "initial" | "password_changed" | "complete" = "initial";
  let workspaceName = "Lanting";

  const profile = () => ({
    user_id: USER_ID,
    email: "admin@example.invalid",
    display_name: "Administrator",
    tenant_id: TENANT_ID,
    memberships: [
      {
        space_id: SPACE_ID,
        space_name: workspaceName,
        role: "owner",
      },
    ],
    preferences: {},
    must_change_password: onboarding === "initial",
    setup_completed: onboarding === "complete",
  });

  const app = await open("./App.tsx", {
    width: 1280,
    height: 800,
    platform: "ios",
    storage: {
      "client.config": JSON.stringify({
        serverUrl: BASE,
        serverName: "本地 Lanting",
      }),
    },
    network: {
      [`GET ${BASE}/auth/config`]: {
        body: { mode: "password", features: { experimental: true } },
      },
      [`POST ${BASE}/auth/password/login`]: {
        body: {
          access_token: ACCESS_TOKEN,
          token_type: "Bearer",
          expires_in: 3600,
          user_id: USER_ID,
          email: "admin@example.invalid",
          display_name: "Administrator",
          tenant_id: TENANT_ID,
          must_change_password: true,
          setup_completed: false,
        },
      },
      [`POST ${BASE}/auth/password/change`]: () => {
        onboarding = "password_changed";
        return {
          body: { must_change_password: false, setup_completed: false },
        };
      },
      [`POST ${BASE}/auth/setup`]: (request) => {
        const body = JSON.parse(request.body ?? "{}") as {
          workspace_name?: string;
        };
        workspaceName = body.workspace_name?.trim() || workspaceName;
        onboarding = "complete";
        return { body: profile() };
      },
      [`GET ${BASE}/me`]: () => ({ body: profile() }),
      [`GET ${BASE}/sessions`]: { body: [] },
      [`GET ${BASE}/projects`]: { body: [] },
      [`GET ${BASE}/models`]: { body: MODELS },
      [`GET ${BASE}/usage`]: { body: USAGE_SUMMARY },
      [`GET ${BASE}/agents`]: { body: [] },
      [`GET ${BASE}/prompts`]: { body: [] },
      [`GET ${BASE}/notifications?limit=50`]: { body: [] },
      [`GET ${BASE}/workspace/config`]: {
        body: {
          space: {
            id: SPACE_ID,
            name: workspaceName,
            parent_space_id: null,
            inherit_from_parent: false,
          },
          inherit_from_parent: false,
          ancestors: [],
          allowed_models: [],
          workspace_instructions: "",
          models: MODELS,
          mcp_servers: [],
          skills: [],
          plugins: [],
        },
      },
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
    },
  });

  await app.waitFor("id:auth-email");
  await app.type("id:auth-email", "admin@example.invalid");
  await app.type("id:auth-password", "initial-password");
  await app.press("id:auth-login");

  await app.waitFor("id:auth-current-password");
  await app.type("id:auth-current-password", "initial-password");
  await app.type("id:auth-new-password", "new-password-1234");
  await app.type("id:auth-confirm-password", "new-password-1234");
  await app.press("id:auth-change-password");

  await app.waitFor("id:setup-workspace-name");
  await app.clear("id:setup-workspace-name");
  await app.type("id:setup-workspace-name", "兰亭研发");
  await app.press("id:setup-submit");

  await app.waitFor("text:新会话");
  expect(app.texts()).toContain("兰亭研发");
  expect(app.storage()["auth.token"]).toBe(ACCESS_TOKEN);
  expect(
    app.requests().some((request) => request.url === `${BASE}/auth/setup`),
  ).toBe(true);
});
