import { expect, open, test } from "nsh/test";
import type { StubRequest, StubResponse } from "nsh/test";

import {
  MODELS,
  PROJECT_ALPHA,
  SESSION_ALPHA,
  USAGE_SUMMARY,
} from "./src/api-fixtures";

const BASE = "https://api.lanting.example";
const SPACE_ID = "00000000-0000-0000-0000-0000000007f1";
const USER_ID = "00000000-0000-0000-0000-0000000007f2";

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
        email: "member@example.invalid",
        display_name: "Member",
        tenant_id: "00000000-0000-0000-0000-0000000007f0",
        memberships: [{ space_id: SPACE_ID, space_name: "General", role: "owner" }],
        preferences: {},
      },
    },
    [`GET ${BASE}/sessions`]: { body: [SESSION_ALPHA] },
    [`GET ${BASE}/sessions/${SESSION_ALPHA.id}/messages?limit=200`]: { body: [] },
    [`GET ${BASE}/projects`]: { body: [PROJECT_ALPHA] },
    [`GET ${BASE}/models`]: { body: MODELS },
    [`GET ${BASE}/usage`]: { body: USAGE_SUMMARY },
    [`GET ${BASE}/notifications?limit=50`]: { body: [] },
    ...overrides,
  };
}

test("通知面板显示未读并可单条与全部已读", async () => {
  const unread = {
    id: "n1",
    kind: "group_message",
    title: "群聊新消息",
    body: "Member 在“学习小组”中发送了新消息",
    link: `session:${SESSION_ALPHA.id}`,
    read_at: null,
    created_at: "2026-01-01T09:00:00Z",
  };
  const second = {
    id: "n2",
    kind: "task",
    title: "定时任务已运行",
    body: "Daily brief",
    link: `session:${SESSION_ALPHA.id}`,
    read_at: null,
    created_at: "2026-01-01T07:00:00Z",
  };
  const app = await open("./App.tsx", {
    width: 1280,
    height: 800,
    platform: "macos",
    storage: {
      "auth.token": "test-token",
      "workspace.active_space": SPACE_ID,
    },
    network: workspace({
      [`GET ${BASE}/notifications?limit=50`]: { body: [unread, second] },
      [`POST ${BASE}/notifications/n1/read`]: {
        body: { ...unread, read_at: "2026-01-01T10:00:00Z" },
      },
      [`POST ${BASE}/notifications/read-all`]: { body: { updated: 1 } },
    }),
  });

  await app.waitUntil(() => app.shows("id:notifications-button"));
  await app.press("id:notifications-button");
  await app.waitFor("id:notifications-dialog");
  await app.waitFor("id:notifications-system-status");
  expect(app.texts()).toContain("群聊新消息");
  await app.press("id:notification-read-n1");
  await app.waitUntil(() =>
    app
      .requests()
      .some(
        (request) =>
          request.method === "POST" && request.url === `${BASE}/notifications/n1/read`,
      ),
  );
  await app.press("id:notifications-read-all");
  await app.waitUntil(() =>
    app
      .requests()
      .some(
        (request) =>
          request.method === "POST" && request.url === `${BASE}/notifications/read-all`,
      ),
  );
});
