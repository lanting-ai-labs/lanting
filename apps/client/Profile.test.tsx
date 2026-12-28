import { expect, open, test } from "nsh/test";
import type { StubRequest, StubResponse } from "nsh/test";

import { MODELS, PROJECT_ALPHA, SESSION_ALPHA, USAGE_SUMMARY } from "./src/api-fixtures";
import type { AuthConfig, Me } from "./src/api";

const BASE = "https://api.lanting.example";
const SPACE_ID = "00000000-0000-0000-0000-0000000002d1";
const USER_ID = "00000000-0000-0000-0000-0000000002d2";

type Routes = Record<
  string,
  StubResponse | ((request: StubRequest) => StubResponse | Promise<StubResponse>)
>;

const AUTH_CONFIG: AuthConfig = {
  mode: "dev",
  features: { experimental: true },
};

function baseMe(preferences: Record<string, unknown> = {}): Me {
  return {
    user_id: USER_ID,
    email: "member@example.invalid",
    display_name: "Member",
    tenant_id: "00000000-0000-0000-0000-0000000002d0",
    memberships: [{ space_id: SPACE_ID, space_name: "General", role: "owner" }],
    preferences,
  };
}

function openProfile(current: { value: Me }, overrides: Routes = {}) {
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
      [`GET ${BASE}/me`]: () => ({ body: current.value }),
      [`GET ${BASE}/sessions`]: { body: [SESSION_ALPHA] },
      [`GET ${BASE}/sessions/${SESSION_ALPHA.id}/messages?limit=200`]: { body: [] },
      [`GET ${BASE}/projects`]: { body: [PROJECT_ALPHA] },
      [`GET ${BASE}/models`]: { body: MODELS },
      [`GET ${BASE}/usage`]: { body: USAGE_SUMMARY },
      [`GET ${BASE}/credentials`]: { body: [] },
      ...overrides,
    },
  });
}

test("可以保存显示名称和偏好设置并保留未知字段", async () => {
  const current = {
    value: baseMe({ theme_hint: "keep-me" }),
  };
  const app = await openProfile(current, {
    [`PATCH ${BASE}/me`]: (request) => {
      const body = JSON.parse(request.body ?? "{}") as {
        display_name?: string;
        preferences?: Record<string, unknown>;
      };
      current.value = {
        ...current.value,
        display_name: body.display_name ?? current.value.display_name,
        preferences: body.preferences ?? current.value.preferences,
      };
      return { body: current.value };
    },
  });

  await app.press("id:settings-button");
  await app.waitFor("id:settings-tab-profile");
  await app.press("id:settings-tab-profile");
  await app.waitFor("id:profile-display-name");

  await app.clear("id:profile-display-name");
  await app.type("id:profile-display-name", "Ada");
  await app.type("id:profile-default-model", "openai:gpt-4o");
  await app.type("id:profile-custom-instructions", "Use tables");
  await app.press("id:profile-response-style");
  await app.waitFor("text:高效");
  await app.press("text:高效");
  await app.press("id:profile-tts-voice");
  await app.waitFor("text:Coral");
  await app.press("text:Coral");
  await app.press("id:profile-show-archived");
  await app.press("id:profile-save-memories");
  await app.press("id:profile-reference-memories");
  await app.press("id:profile-reference-chat-history");
  await app.press("id:profile-save");
  await app.waitFor("id:profile-saved");

  const patch = app
    .requests()
    .find((request) => request.method === "PATCH" && request.url === `${BASE}/me`);
  expect(JSON.parse(patch?.body ?? "{}")).toEqual({
    display_name: "Ada",
    preferences: {
      theme_hint: "keep-me",
      default_model: "openai:gpt-4o",
      custom_instructions: "Use tables",
      response_style: "efficient",
      tts_voice: "coral",
      show_archived: true,
      save_memories: false,
      reference_saved_memories: false,
      reference_chat_history: false,
    },
  });
});

test("偏好 show_archived 会在启动时加载归档会话", async () => {
  const current = {
    value: baseMe({ show_archived: true }),
  };
  const app = await openProfile(current, {
    [`GET ${BASE}/sessions?archived=true`]: { body: [] },
  });
  await app.waitUntil(() =>
    app
      .requests()
      .some((request) => request.url === `${BASE}/sessions?archived=true`),
  );
});

test("可以导出个人数据并二次确认删除账号", async () => {
  const current = { value: baseMe() };
  const app = await openProfile(current, {
    [`GET ${BASE}/me/export`]: {
      body: {
        user: { email: "member@example.invalid" },
        sessions: [],
      },
    },
    [`DELETE ${BASE}/me`]: { status: 204 },
  });

  await app.press("id:settings-button");
  await app.waitFor("id:settings-tab-profile");
  await app.press("id:settings-tab-profile");
  await app.waitFor("id:profile-export-data");
  await app.press("id:profile-export-data");
  await app.waitFor("id:profile-export-preview");
  expect(app.texts()).toContain("数据已导出，可复制保存");
  await app.press("id:profile-copy-export");

  app.onDialog(() => "删除");
  await app.press("id:profile-delete-account");
  await app.waitUntil(() =>
    app
      .requests()
      .some((request) => request.method === "DELETE" && request.url === `${BASE}/me`),
  );
});
