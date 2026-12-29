import { expect, open, test } from "nsh/test";
import type { StubRequest, StubResponse } from "nsh/test";

import {
  MODELS,
  PROJECT_ALPHA,
  SESSION_ALPHA,
  SESSION_ALPHA_ID,
  SESSION_BETA,
  SESSION_BETA_ID,
  USAGE_SUMMARY,
} from "./src/api-fixtures";

const BASE = "https://api.lanting.example";
const SPACE_ID = "00000000-0000-0000-0000-0000000007d1";
const USER_ID = "00000000-0000-0000-0000-0000000007d2";
const LOCK_TOKEN = "locked-chat-token-for-test";

type Routes = Record<
  string,
  StubResponse | ((request: StubRequest) => StubResponse | Promise<StubResponse>)
>;

function workspace(overrides: Routes = {}): Routes {
  return {
    [`GET ${BASE}/auth/config`]: {
      body: { mode: "dev", features: { experimental: true } },
    },
    [`GET ${BASE}/me`]: {
      body: {
        user_id: USER_ID,
        email: "member",
        display_name: "Member",
        tenant_id: "00000000-0000-0000-0000-0000000007d0",
        memberships: [{ space_id: SPACE_ID, space_name: "General", role: "owner" }],
        preferences: {},
      },
    },
    [`GET ${BASE}/sessions`]: { body: [SESSION_ALPHA, SESSION_BETA] },
    [`GET ${BASE}/sessions/${SESSION_ALPHA_ID}/messages?limit=200`]: { body: [] },
    [`GET ${BASE}/sessions/${SESSION_BETA_ID}/messages?limit=200`]: { body: [] },
    [`GET ${BASE}/sessions/${SESSION_ALPHA_ID}/feedback`]: { body: [] },
    [`GET ${BASE}/sessions/${SESSION_BETA_ID}/feedback`]: { body: [] },
    [`GET ${BASE}/sessions/${SESSION_ALPHA_ID}/family`]: {
      body: [
        {
          id: SESSION_ALPHA_ID,
          title: SESSION_ALPHA.title,
          parent_session_id: null,
          branch_point_message_id: null,
          branch_point_index: null,
          created_at: SESSION_ALPHA.created_at,
          updated_at: SESSION_ALPHA.updated_at,
        },
      ],
    },
    [`GET ${BASE}/sessions/${SESSION_BETA_ID}/family`]: {
      body: [
        {
          id: SESSION_BETA_ID,
          title: SESSION_BETA.title,
          parent_session_id: null,
          branch_point_message_id: null,
          branch_point_index: null,
          created_at: SESSION_BETA.created_at,
          updated_at: SESSION_BETA.updated_at,
        },
      ],
    },
    [`GET ${BASE}/projects`]: { body: [PROJECT_ALPHA] },
    [`GET ${BASE}/models`]: { body: MODELS },
    [`GET ${BASE}/usage`]: { body: USAGE_SUMMARY },
    ...overrides,
  };
}

test("锁定会话会隐藏、验证 PIN 后显示并支持解除锁定", async () => {
  let locked = false;
  const app = await open("./App.tsx", {
    width: 1280,
    height: 800,
    platform: "macos",
    storage: {
      "auth.token": "test-token",
      "workspace.active_space": SPACE_ID,
    },
    network: workspace({
      [`GET ${BASE}/sessions`]: () => ({
        body: locked ? [SESSION_BETA] : [SESSION_ALPHA, SESSION_BETA],
      }),
      [`GET ${BASE}/me/locked-chat-pin`]: {
        body: {
          configured: true,
          locked_until: null,
          attempts_remaining: 5,
        },
      },
      [`POST ${BASE}/sessions/${SESSION_ALPHA_ID}/lock`]: () => {
        locked = true;
        return { body: SESSION_ALPHA };
      },
      [`POST ${BASE}/me/locked-chat/unlock`]: {
        body: {
          token: LOCK_TOKEN,
          expires_at: "2030-01-01T00:00:00Z",
        },
      },
      [`GET ${BASE}/sessions/locked`]: { body: [SESSION_ALPHA] },
      [`POST ${BASE}/sessions/${SESSION_ALPHA_ID}/unlock`]: () => {
        locked = false;
        return { body: SESSION_ALPHA };
      },
    }),
  });

  await app.waitFor(`id:session-row-${SESSION_ALPHA_ID}`);
  await app.press(`id:session-menu-${SESSION_ALPHA_ID}`);
  await app.press(`id:session-lock-${SESSION_ALPHA_ID}`);
  await app.waitUntil(() => !app.shows(`id:session-row-${SESSION_ALPHA_ID}`));
  expect(app.texts()).toContain("会话已锁定");

  await app.press("id:locked-chats-button");
  await app.waitFor("id:locked-chats-dialog");
  await app.type("id:locked-chats-pin", "1234");
  await app.press("id:locked-chats-unlock");
  await app.waitFor(`id:locked-session-${SESSION_ALPHA_ID}`);

  const listed = app
    .requests()
    .find(
      (request) =>
        request.method === "GET" &&
        request.url === `${BASE}/sessions/locked`,
    );
  expect(
    listed?.headers["x-lanting-locked-chat"] ??
      listed?.headers["X-Lanting-Locked-Chat"],
  ).toBe(LOCK_TOKEN);

  await app.press(`id:locked-session-open-${SESSION_ALPHA_ID}`);
  await app.waitFor(`id:session-row-${SESSION_BETA_ID}`);
  await app.waitUntil(() => app.texts().some((text) => text === "已有会话"));
  const transcript = app
    .requests()
    .filter(
      (request) =>
        request.method === "GET" &&
        request.url ===
          `${BASE}/sessions/${SESSION_ALPHA_ID}/messages?limit=200`,
    )
    .at(-1);
  expect(
    transcript?.headers["x-lanting-locked-chat"] ??
      transcript?.headers["X-Lanting-Locked-Chat"],
  ).toBe(LOCK_TOKEN);

  await app.press("id:locked-chats-button");
  await app.waitFor(`id:locked-session-${SESSION_ALPHA_ID}`);
  await app.press(`id:locked-session-unlock-${SESSION_ALPHA_ID}`);
  await app.waitUntil(() => app.shows(`id:session-row-${SESSION_ALPHA_ID}`));
  const unlock = app
    .requests()
    .find(
      (request) =>
        request.method === "POST" &&
        request.url === `${BASE}/sessions/${SESSION_ALPHA_ID}/unlock`,
    );
  expect(
    unlock?.headers["x-lanting-locked-chat"] ??
      unlock?.headers["X-Lanting-Locked-Chat"],
  ).toBe(LOCK_TOKEN);
});
