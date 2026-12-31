import { expect, open, test } from "nsh/test";

import { MODELS, PROJECT_ALPHA, SESSION_ALPHA, USAGE_SUMMARY } from "./src/api-fixtures";
import type { Goal, Plan } from "./src/api";

const BASE = "https://api.lanting.example";
const SPACE_ID = "00000000-0000-0000-0000-0000000008f1";
const USER_ID = "00000000-0000-0000-0000-0000000008f2";
const PLAN_ID = "00000000-0000-0000-0000-0000000009a1";
const GOAL_ID = "00000000-0000-0000-0000-0000000009b1";

function plan(status: Plan["status"]): Plan {
  return {
    id: PLAN_ID,
    session_id: SESSION_ALPHA.id,
    source_run_id: "00000000-0000-0000-0000-0000000009c1",
    title: "发布新版帮助中心",
    objective: "完成迁移和上线验证",
    assumptions: [],
    status,
    version: 2,
    confirmed_at: status === "confirmed" ? "2023-11-14T22:13:20Z" : null,
    created_at: "2023-11-14T22:13:20Z",
    updated_at: "2023-11-14T22:13:20Z",
    steps: [
      {
        id: "00000000-0000-0000-0000-0000000009d1",
        position: 0,
        title: "确认信息架构",
        detail: "核对栏目和旧链接",
        completion_criteria: "清单确认",
        checkpoint: false,
      },
      {
        id: "00000000-0000-0000-0000-0000000009d2",
        position: 1,
        title: "切换域名",
        detail: "完成重定向验证",
        completion_criteria: "旧链接全部通过",
        checkpoint: true,
      },
    ],
  };
}

function goal(status: Goal["status"]): Goal {
  return {
    id: GOAL_ID,
    session_id: SESSION_ALPHA.id,
    source_plan_id: PLAN_ID,
    title: "发布新版帮助中心",
    objective: "完成迁移和上线验证",
    completion_criteria: "所有步骤完成",
    status,
    pause_reason: null,
    acting_user_id: USER_ID,
    active_run_id: status === "active" ? "00000000-0000-0000-0000-0000000009e1" : null,
    started_at: status === "active" ? "2023-11-14T22:13:20Z" : null,
    finished_at: null,
    created_at: "2023-11-14T22:13:20Z",
    updated_at: "2023-11-14T22:13:20Z",
    steps: plan("confirmed").steps.map((step, index) => ({
      ...step,
      status: index === 0 && status === "active" ? "in_progress" : "pending",
      evidence: [],
      started_at: null,
      completed_at: null,
    })),
    events: [],
  };
}

test("确认计划会转为目标并立即开始第一步", async () => {
  let currentPlan = plan("draft");
  let currentGoal: Goal | null = null;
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
          email: "member@example.invalid",
          display_name: "Member",
          tenant_id: "00000000-0000-0000-0000-0000000008f0",
          memberships: [{ space_id: SPACE_ID, space_name: "General", role: "owner" }],
          preferences: {},
        },
      },
      [`GET ${BASE}/sessions`]: { body: [SESSION_ALPHA] },
      [`GET ${BASE}/sessions/${SESSION_ALPHA.id}/messages?limit=200`]: { body: [] },
      [`GET ${BASE}/sessions/${SESSION_ALPHA.id}/feedback`]: { body: [] },
      [`GET ${BASE}/sessions/${SESSION_ALPHA.id}/plans`]: {
        body: [currentPlan],
      },
      [`GET ${BASE}/sessions/${SESSION_ALPHA.id}/goals`]: {
        body: currentGoal ? [currentGoal] : [],
      },
      [`POST ${BASE}/plans/${PLAN_ID}/confirm`]: () => {
        currentPlan = plan("confirmed");
        currentGoal = goal("active");
        return { status: 201, body: { plan: currentPlan, goal: currentGoal } };
      },
      [`GET ${BASE}/projects`]: { body: [PROJECT_ALPHA] },
      [`GET ${BASE}/models`]: { body: MODELS },
      [`GET ${BASE}/usage`]: { body: USAGE_SUMMARY },
    },
  });

  await app.press("id:open-plan-goal");
  await app.waitFor("id:confirm-plan");
  await app.press("id:confirm-plan");
  await app.waitFor("text:计划已确认，目标已开始");
  await app.press("id:close-plan-goal");

  const confirmation = app
    .requests()
    .find(
      (request) =>
        request.method === "POST" &&
        request.url === `${BASE}/plans/${PLAN_ID}/confirm`,
    );
  expect(Boolean(confirmation)).toBe(true);
  expect(
    app
      .requests()
      .filter(
        (request) =>
          request.method === "GET" &&
          request.url === `${BASE}/sessions/${SESSION_ALPHA.id}/goals`,
      ).length,
  ).toBeGreaterThan(1);
});

test("活动目标会在对话顶部显示当前步骤", async () => {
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
          email: "member@example.invalid",
          display_name: "Member",
          tenant_id: "00000000-0000-0000-0000-0000000008f0",
          memberships: [{ space_id: SPACE_ID, space_name: "General", role: "owner" }],
          preferences: {},
        },
      },
      [`GET ${BASE}/sessions`]: { body: [SESSION_ALPHA] },
      [`GET ${BASE}/sessions/${SESSION_ALPHA.id}/messages?limit=200`]: { body: [] },
      [`GET ${BASE}/sessions/${SESSION_ALPHA.id}/feedback`]: { body: [] },
      [`GET ${BASE}/sessions/${SESSION_ALPHA.id}/plans`]: { body: [] },
      [`GET ${BASE}/sessions/${SESSION_ALPHA.id}/goals`]: {
        body: [goal("active")],
      },
      [`GET ${BASE}/projects`]: { body: [PROJECT_ALPHA] },
      [`GET ${BASE}/models`]: { body: MODELS },
      [`GET ${BASE}/usage`]: { body: USAGE_SUMMARY },
    },
  });

  await app.waitFor("id:active-goal-banner");
  expect(app.shows("text:第 1 步 · 确认信息架构")).toBe(true);
});
