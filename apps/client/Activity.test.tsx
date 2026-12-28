import { expect, open, test } from "nsh/test";
import type { StubRequest, StubResponse } from "nsh/test";

import {
  MODELS,
  PROJECT_ALPHA,
  SESSION_ALPHA,
  SESSION_BETA,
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
    [`GET ${BASE}/sessions`]: { body: [SESSION_ALPHA, SESSION_BETA] },
    [`GET ${BASE}/sessions/${SESSION_ALPHA.id}/messages?limit=200`]: { body: [] },
    [`GET ${BASE}/sessions/${SESSION_BETA.id}/messages?limit=200`]: { body: [] },
    [`GET ${BASE}/projects`]: { body: [PROJECT_ALPHA] },
    [`GET ${BASE}/models`]: { body: MODELS },
    [`GET ${BASE}/usage`]: { body: USAGE_SUMMARY },
    [`GET ${BASE}/notifications?limit=50`]: { body: [] },
    ...overrides,
  };
}

const activity = {
  working: [
    {
      id: "run-active",
      kind: "run",
      title: "正在生成发布说明",
      detail: "gpt-4o · streaming",
      status: "streaming",
      session_id: SESSION_BETA.id,
      run_id: "run-active",
      task_id: null,
      link: `session:${SESSION_BETA.id}`,
      occurred_at: "2026-01-01T09:00:00Z",
      due_at: null,
    },
  ],
  done: [
    {
      id: "run-done",
      kind: "run",
      title: "整理会议纪要",
      detail: "gpt-4o-mini · completed",
      status: "completed",
      session_id: SESSION_ALPHA.id,
      run_id: "run-done",
      task_id: null,
      link: `session:${SESSION_ALPHA.id}`,
      occurred_at: "2026-01-01T08:00:00Z",
      due_at: null,
    },
  ],
  watching: [
    {
      id: "task-1",
      kind: "task",
      title: "每日简报",
      detail: "interval · 下次 2026-01-02T09:00:00Z",
      status: "watching",
      session_id: SESSION_ALPHA.id,
      run_id: null,
      task_id: "task-1",
      link: null,
      occurred_at: "2026-01-01T07:00:00Z",
      due_at: "2026-01-02T09:00:00Z",
    },
  ],
  reminders: [
    {
      id: "notification-1",
      kind: "notification",
      title: "任务已运行",
      detail: "每日简报已完成",
      status: "unread",
      session_id: null,
      run_id: null,
      task_id: null,
      link: null,
      occurred_at: "2026-01-01T06:00:00Z",
      due_at: null,
    },
  ],
};

test("活动面板展示运行、关注任务与提醒并可打开会话", async () => {
  const app = await open("./App.tsx", {
    width: 1280,
    height: 800,
    platform: "macos",
    storage: {
      "auth.token": "test-token",
      "workspace.active_space": SPACE_ID,
    },
    network: workspace({
      [`GET ${BASE}/activity?limit=20`]: { body: activity },
    }),
  });

  await app.waitUntil(() => app.shows("id:activity-button"));
  await app.press("id:activity-button");
  await app.waitFor("id:activity-dialog");
  await app.waitUntil(() => app.shows("id:activity-working-run-active"));

  expect(app.texts()).toContain("正在执行");
  expect(app.texts()).toContain("正在生成发布说明");
  expect(app.texts()).toContain("整理会议纪要");
  expect(app.texts()).toContain("每日简报");
  expect(app.texts()).toContain("任务已运行");
  expect(app.texts()).toContain("生成中");
  expect(app.texts()).toContain("未读");

  await app.press("id:activity-working-run-active-open");
  await app.waitUntil(() =>
    app
      .requests()
      .some(
        (request) =>
          request.method === "GET" &&
          request.url === `${BASE}/sessions/${SESSION_BETA.id}/messages?limit=200`,
      ),
  );
  await app.waitUntil(() => !app.shows("id:activity-dialog"));

  const beforeRefresh = app
    .requests()
    .filter((request) => request.url === `${BASE}/activity?limit=20`).length;
  await app.press("id:activity-button");
  await app.waitFor("id:activity-dialog");
  await app.press("id:activity-refresh");
  await app.waitUntil(
    () =>
      app
        .requests()
        .filter((request) => request.url === `${BASE}/activity?limit=20`).length >
      beforeRefresh,
  );
  await app.press("id:activity-close");
  await app.waitUntil(() => !app.shows("id:activity-dialog"));
});
