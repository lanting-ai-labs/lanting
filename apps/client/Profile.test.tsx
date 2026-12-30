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
      [`GET ${BASE}/me/builder-profile`]: {
        body: {
          display_name: "Member",
          website_url: null,
          domain: null,
          domain_verified: false,
        },
      },
      [`GET ${BASE}/me/public-profile`]: {
        body: {
          display_name: current.value.display_name,
          slug: null,
          bio: "",
          is_public: false,
          path: null,
          sites: [],
          available_sites: [],
          updated_at: null,
        },
      },
      [`GET ${BASE}/me/locked-chat-pin`]: {
        body: {
          configured: false,
          locked_until: null,
          attempts_remaining: 5,
        },
      },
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
  await app.press("id:profile-default-model");
  await app.waitFor("text:GPT-4o");
  await app.press("text:GPT-4o");
  await app.type("id:profile-nickname", "Ada");
  await app.type("id:profile-occupation", "Researcher");
  await app.type("id:profile-about-user", "Builds developer tools");
  await app.type("id:profile-custom-instructions", "Use tables");
  await app.press("id:profile-response-style");
  await app.waitFor("text:高效");
  await app.press("text:高效");
  await app.press("id:profile-tts-voice");
  await app.waitFor("text:Coral");
  await app.press("text:Coral");
  await app.press("id:profile-speech-language");
  await app.waitFor("text:English (US)");
  await app.press("text:English (US)");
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
      nickname: "Ada",
      occupation: "Researcher",
      about_user: "Builds developer tools",
      custom_instructions: "Use tables",
      response_style: "efficient",
      tts_voice: "coral",
      speech_language: "en-US",
      show_archived: true,
      save_memories: false,
      reference_saved_memories: false,
      reference_chat_history: false,
    },
  });
});

test("工具调用步数上限可以选择不限制", async () => {
  const current = {
    value: baseMe(),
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
  await app.waitFor("id:profile-tool-max-steps-trigger");
  await app.press("id:profile-tool-max-steps-trigger");
  await app.waitFor("text:不限制");
  await app.press("text:不限制");
  await app.press("id:profile-save");
  await app.waitFor("id:profile-saved");

  const patch = app
    .requests()
    .find((request) => request.method === "PATCH" && request.url === `${BASE}/me`);
  const body = JSON.parse(patch?.body ?? "{}") as {
    preferences?: Record<string, unknown>;
  };
  expect(body.preferences?.tool_max_steps).toBe(0);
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

test("可以设置和保存锁定会话 PIN", async () => {
  const current = { value: baseMe() };
  let configured = false;
  const app = await openProfile(current, {
    [`GET ${BASE}/me/locked-chat-pin`]: () => ({
      body: {
        configured,
        locked_until: null,
        attempts_remaining: 5,
      },
    }),
    [`PUT ${BASE}/me/locked-chat-pin`]: (request) => {
      const body = JSON.parse(request.body ?? "{}") as { pin: string };
      configured = body.pin === "1234";
      return {
        body: {
          configured,
          locked_until: null,
          attempts_remaining: 5,
        },
      };
    },
  });

  await app.press("id:settings-button");
  await app.waitFor("id:settings-tab-profile");
  await app.press("id:settings-tab-profile");
  await app.waitFor("id:locked-chat-panel");
  await app.type("id:locked-chat-new-pin", "1234");
  await app.type("id:locked-chat-confirm-pin", "1234");
  await app.press("id:locked-chat-pin-save");
  await app.waitFor("id:locked-chat-pin-saved");
  const saved = app
    .requests()
    .find(
      (request) =>
        request.method === "PUT" &&
        request.url === `${BASE}/me/locked-chat-pin`,
    );
  expect(JSON.parse(saved?.body ?? "{}")).toEqual({ pin: "1234" });
});

test("可以保存公开资料并选择展示已发布 Site", async () => {
  const current = { value: baseMe() };
  const site = {
    id: "00000000-0000-0000-0000-0000000009a1",
    slug: "ada-portfolio",
    title: "Ada portfolio",
    description: "Selected work",
    kind: "code" as const,
    language: "html",
    path: "/sites/ada-portfolio",
    updated_at: "2023-11-14T22:13:20Z",
  };
  let publicProfile: {
    display_name: string;
    slug: string | null;
    bio: string;
    is_public: boolean;
    path: string | null;
    sites: typeof site[];
    available_sites: typeof site[];
    updated_at: string | null;
  } = {
    display_name: current.value.display_name,
    slug: null,
    bio: "",
    is_public: false,
    path: null,
    sites: [],
    available_sites: [site],
    updated_at: null,
  };
  const app = await openProfile(current, {
    [`GET ${BASE}/me/public-profile`]: () => ({ body: publicProfile }),
    [`PUT ${BASE}/me/public-profile`]: (request) => {
      const body = JSON.parse(request.body ?? "{}") as {
        slug: string;
        bio: string;
        is_public: boolean;
      };
      publicProfile = {
        ...publicProfile,
        slug: body.slug,
        bio: body.bio,
        is_public: body.is_public,
        path: `/profiles/${body.slug}`,
        updated_at: "2023-11-14T22:13:20Z",
      };
      return { body: publicProfile };
    },
    [`PUT ${BASE}/me/public-profile/sites/${site.id}`]: () => {
      publicProfile = { ...publicProfile, sites: [site] };
      return { body: publicProfile };
    },
  });

  await app.press("id:settings-button");
  await app.waitFor("id:settings-tab-profile");
  await app.press("id:settings-tab-profile");
  await app.waitFor("id:public-profile-panel");
  await app.waitFor(`id:public-profile-site-${site.id}`);
  await app.clear("id:public-profile-slug");
  await app.type("id:public-profile-slug", "ada-labs");
  await app.type("id:public-profile-bio", "Builds useful tools");
  await app.press("id:public-profile-public");
  await app.press("id:public-profile-save");
  await app.waitFor("id:public-profile-saved");
  await app.waitUntil(() =>
    app.texts().some((text) => text.includes("/profiles/ada-labs")),
  );

  const update = app
    .requests()
    .find(
      (request) =>
        request.method === "PUT" &&
        request.url === `${BASE}/me/public-profile`,
    );
  expect(JSON.parse(update?.body ?? "{}")).toEqual({
    slug: "ada-labs",
    bio: "Builds useful tools",
    is_public: true,
  });

  await app.press(`id:public-profile-site-${site.id}`);
  await app.waitUntil(() =>
    app.texts().some((text) => text.includes("已展示“Ada portfolio”")),
  );
  expect(
    app
      .requests()
      .some(
        (request) =>
          request.method === "PUT" &&
          request.url === `${BASE}/me/public-profile/sites/${site.id}`,
      ),
  ).toBe(true);
});

test("可以保存发布者资料并验证域名", async () => {
  const current = { value: baseMe() };
  let profile = {
    display_name: "Member",
    website_url: null as string | null,
    domain: null as string | null,
    domain_verified: false,
    verification_token: null as string | null,
    verification_record: null as string | null,
    verification_value: null as string | null,
  };
  const app = await openProfile(current, {
    [`GET ${BASE}/me/builder-profile`]: () => ({ body: profile }),
    [`PUT ${BASE}/me/builder-profile`]: (request) => {
      const body = JSON.parse(request.body ?? "{}") as {
        display_name: string;
        website_url?: string | null;
      };
      profile = {
        ...profile,
        display_name: body.display_name,
        website_url: body.website_url ?? null,
        domain: "docs.example.invalid",
        verification_token: "verify-token",
        verification_record: "_lanting.docs.example.invalid",
        verification_value: "lanting-verification=verify-token",
      };
      return { body: profile };
    },
    [`POST ${BASE}/me/builder-profile/verify`]: () => {
      profile = {
        ...profile,
        domain_verified: true,
        verification_token: null,
        verification_value: null,
      };
      return { body: profile };
    },
  });

  await app.press("id:settings-button");
  await app.waitFor("id:settings-tab-profile");
  await app.press("id:settings-tab-profile");
  await app.waitFor("id:builder-name");
  await app.clear("id:builder-name");
  await app.type("id:builder-name", "Ada Labs");
  await app.type("id:builder-website", "https://docs.example.invalid");
  await app.press("id:builder-save");
  await app.waitFor("id:builder-saved");
  await app.waitFor("id:builder-verification-record");
  expect(app.texts().some((text) => text.includes("_lanting.docs.example.invalid"))).toBe(
    true,
  );
  const save = app
    .requests()
    .find(
      (request) =>
        request.method === "PUT" &&
        request.url === `${BASE}/me/builder-profile`,
    );
  expect(JSON.parse(save?.body ?? "{}")).toEqual({
    display_name: "Ada Labs",
    website_url: "https://docs.example.invalid",
  });

  await app.press("id:builder-copy-verification");
  await app.press("id:builder-verify");
  await app.waitFor("text:域名已验证");
  await app.waitUntil(() =>
    app
      .requests()
      .some(
        (request) =>
          request.method === "POST" &&
          request.url === `${BASE}/me/builder-profile/verify`,
      ),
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

test("可以归档、恢复并永久删除当前用户的全部会话", async () => {
  const current = { value: baseMe() };
  const app = await openProfile(current, {
    [`POST ${BASE}/sessions/bulk`]: (request) => {
      const body = JSON.parse(request.body ?? "{}");
      return {
        body: {
          action: body.action,
          affected: 1,
        },
      };
    },
  });

  await app.press("id:settings-button");
  await app.waitFor("id:settings-tab-profile");
  await app.press("id:settings-tab-profile");
  await app.waitFor("id:profile-archive-all");

  app.onDialog(() => "归档");
  await app.press("id:profile-archive-all");
  await app.waitFor("text:/已归档 1 个会话/");

  await app.press("id:profile-unarchive-all");
  await app.waitFor("text:/已恢复 1 个会话/");

  app.onDialog(() => "永久删除");
  await app.press("id:profile-delete-all-sessions");
  await app.waitFor("text:/已永久删除 1 个会话/");

  const calls = app
    .requests()
    .filter(
      (request) =>
        request.method === "POST" && request.url === `${BASE}/sessions/bulk`,
    )
    .map((request) => JSON.parse(request.body ?? "{}"));
  expect(calls).toEqual([
    { action: "archive", all: true },
    { action: "unarchive", all: true },
    { action: "delete", all: true, confirm: "DELETE_ALL" },
  ]);
});
