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
    [`GET ${BASE}/pulse?limit=10`]: { body: [] },
    ...overrides,
  };
}

const digest = {
  id: "pulse-1",
  title: "Pulse · 2026-01-01",
  summary: "1 个最近会话 · 1 条记忆 · 1 个待办",
  items: [
    {
      kind: "session",
      title: "Recent chat",
      detail: "最近更新 · 01-01 09:00",
      link: "session:abc",
    },
    {
      kind: "memory",
      title: "长期记忆",
      detail: "Prefer concise answers",
      link: null,
    },
  ],
  created_at: "2026-01-01T09:00:00Z",
  read_at: null,
};

test("Pulse 面板可以生成摘要并标记已读", async () => {
  const app = await open("./App.tsx", {
    width: 1280,
    height: 800,
    platform: "macos",
    storage: {
      "auth.token": "test-token",
      "workspace.active_space": SPACE_ID,
    },
    network: workspace({
      [`POST ${BASE}/pulse/generate`]: { body: digest },
      [`POST ${BASE}/pulse/pulse-1/read`]: {
        body: { ...digest, read_at: "2026-01-01T10:00:00Z" },
      },
    }),
  });

  await app.press("id:pulse-button");
  await app.waitFor("id:pulse-dialog");
  await app.press("id:pulse-generate");
  await app.waitFor("id:pulse-digest-pulse-1");
  expect(app.texts()).toContain("Recent chat");
  expect(app.texts()).toContain("Prefer concise answers");

  await app.press("id:pulse-mark-read-pulse-1");
  await app.waitUntil(() =>
    app
      .requests()
      .some(
        (request) =>
          request.method === "POST" && request.url === `${BASE}/pulse/pulse-1/read`,
      ),
  );
});
