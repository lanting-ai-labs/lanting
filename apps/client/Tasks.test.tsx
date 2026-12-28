import { expect, open, test } from "nsh/test";
import type { StubRequest, StubResponse } from "nsh/test";

import { MODELS, PROJECT_ALPHA, SESSION_ALPHA, USAGE_SUMMARY } from "./src/api-fixtures";
import type { ScheduledTask, TaskShare } from "./src/api";

const BASE = "https://api.lanting.example";
const SPACE_ID = "00000000-0000-0000-0000-0000000008f1";
const USER_ID = "00000000-0000-0000-0000-0000000008f2";
const TASK_ID = "00000000-0000-0000-0000-0000000008a1";
const SHARE_ID = "00000000-0000-0000-0000-0000000008b1";
const IMPORTED_ID = "00000000-0000-0000-0000-0000000008a2";
const SHARE_TOKEN = "c".repeat(64);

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
        tenant_id: "00000000-0000-0000-0000-0000000008f0",
        memberships: [{ space_id: SPACE_ID, space_name: "General", role: "owner" }],
        preferences: {},
      },
    },
    [`GET ${BASE}/sessions`]: { body: [SESSION_ALPHA] },
    [`GET ${BASE}/sessions/${SESSION_ALPHA.id}/messages?limit=200`]: { body: [] },
    [`GET ${BASE}/sessions/${SESSION_ALPHA.id}/feedback`]: { body: [] },
    [`GET ${BASE}/projects`]: { body: [PROJECT_ALPHA] },
    [`GET ${BASE}/models`]: { body: MODELS },
    [`GET ${BASE}/usage`]: { body: USAGE_SUMMARY },
    ...overrides,
  };
}

function task(overrides: Partial<ScheduledTask> = {}): ScheduledTask {
  return {
    id: TASK_ID,
    name: "Daily brief",
    prompt: "Summarize the workspace",
    model: null,
    project_id: null,
    session_id: null,
    schedule_kind: "interval",
    interval_minutes: 60,
    timezone: "UTC",
    run_time: null,
    weekdays: [],
    day_of_month: null,
    run_at: null,
    enabled: true,
    last_run_at: null,
    next_run_at: "2023-11-15T00:13:20Z",
    last_run_id: null,
    webhook_configured: false,
    webhook_last_triggered_at: null,
    created_at: "2023-11-14T22:13:20Z",
    updated_at: "2023-11-14T22:13:20Z",
    ...overrides,
  };
}

test("可以创建、立即运行并暂停定时任务", async () => {
  let current: ScheduledTask | null = null;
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
      [`GET ${BASE}/projects`]: { body: [PROJECT_ALPHA] },
      [`GET ${BASE}/models`]: { body: MODELS },
      [`GET ${BASE}/usage`]: { body: USAGE_SUMMARY },
      [`GET ${BASE}/tasks`]: () => ({ body: current ? [current] : [] }),
      [`POST ${BASE}/tasks`]: (request) => {
        const body = JSON.parse(request.body ?? "{}");
        current = task({
          name: body.name,
          prompt: body.prompt,
          interval_minutes: body.interval_minutes,
        });
        return { status: 201, body: current };
      },
      [`POST ${BASE}/tasks/${TASK_ID}/run-now`]: () => {
        current = { ...(current ?? task()), next_run_at: "2023-11-14T22:13:20Z" };
        return { body: current };
      },
      [`PATCH ${BASE}/tasks/${TASK_ID}`]: (request) => {
        const body = JSON.parse(request.body ?? "{}");
        current = { ...(current ?? task()), ...body };
        return { body: current };
      },
    },
  });

  await app.press("id:settings-button");
  await app.waitFor("id:settings-tab-tasks");
  await app.press("id:settings-tab-tasks");
  await app.waitFor("id:task-name");
  await app.type("id:task-name", "Morning digest");
  await app.type("id:task-prompt", "Summarize overnight changes");
  await app.clear("id:task-interval");
  await app.type("id:task-interval", "30");
  await app.press("id:task-save");
  await app.waitFor(`id:task-row-${TASK_ID}`);

  const created = app
    .requests()
    .find((request) => request.method === "POST" && request.url === `${BASE}/tasks`);
  const createdBody = JSON.parse(created?.body ?? "{}");
  expect(createdBody.name).toBe("Morning digest");
  expect(createdBody.prompt).toBe("Summarize overnight changes");
  expect(createdBody.schedule_kind).toBe("interval");
  expect(createdBody.interval_minutes).toBe(30);
  expect(createdBody.enabled).toBe(true);

  await app.press(`id:task-run-now-${TASK_ID}`);
  await app.waitFor("text:已加入立即执行队列");
  await app.press(`id:task-toggle-${TASK_ID}`);
  await app.waitFor("text:已暂停");
});

test("可以创建带时区和星期的每周任务", async () => {
  let created: ScheduledTask | null = null;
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
      [`GET ${BASE}/projects`]: { body: [PROJECT_ALPHA] },
      [`GET ${BASE}/models`]: { body: MODELS },
      [`GET ${BASE}/usage`]: { body: USAGE_SUMMARY },
      [`GET ${BASE}/tasks`]: { body: [] },
      [`POST ${BASE}/tasks`]: (request) => {
        const body = JSON.parse(request.body ?? "{}");
        created = task({
          name: body.name,
          prompt: body.prompt,
          schedule_kind: body.schedule_kind,
          interval_minutes: null,
          timezone: body.timezone,
          run_time: body.run_time,
          weekdays: body.weekdays,
        });
        return { status: 201, body: created };
      },
    },
  });

  await app.press("id:settings-button");
  await app.waitFor("id:settings-tab-tasks");
  await app.press("id:settings-tab-tasks");
  await app.waitFor("id:task-name");
  await app.type("id:task-name", "Weekly review");
  await app.type("id:task-prompt", "Review metrics");
  await app.press("id:task-schedule-kind");
  await app.waitFor("text:每周");
  await app.press("text:每周");
  await app.clear("id:task-timezone");
  await app.type("id:task-timezone", "Asia/Shanghai");
  await app.clear("id:task-run-time");
  await app.type("id:task-run-time", "09:30");
  await app.press("id:task-weekday-1");
  await app.press("id:task-weekday-3");
  await app.press("id:task-save");
  await app.waitUntil(() =>
    app
      .requests()
      .some((request) => request.method === "POST" && request.url === `${BASE}/tasks`),
  );
  const request = app
    .requests()
    .find((item) => item.method === "POST" && item.url === `${BASE}/tasks`);
  const body = JSON.parse(request?.body ?? "{}");
  expect(body.schedule_kind).toBe("weekly");
  expect(body.timezone).toBe("Asia/Shanghai");
  expect(body.run_time).toBe("09:30");
  expect(body.weekdays).toEqual([1, 3]);
  expect(created).not.toBeNull();
});

test("可以创建 Webhook 任务、复制并轮换 URL", async () => {
  const token = "a".repeat(64);
  let current: ScheduledTask | null = null;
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
      [`GET ${BASE}/projects`]: { body: [PROJECT_ALPHA] },
      [`GET ${BASE}/models`]: { body: MODELS },
      [`GET ${BASE}/usage`]: { body: USAGE_SUMMARY },
      [`GET ${BASE}/tasks`]: () => ({ body: current ? [current] : [] }),
      [`POST ${BASE}/tasks`]: (request) => {
        const body = JSON.parse(request.body ?? "{}");
        current = task({
          name: body.name,
          prompt: body.prompt,
          schedule_kind: "webhook",
          interval_minutes: null,
          timezone: body.timezone,
          next_run_at: null,
        });
        return { status: 201, body: current };
      },
      [`POST ${BASE}/tasks/${TASK_ID}/webhook`]: () => {
        current = { ...(current ?? task()), webhook_configured: true };
        return {
          status: 201,
          body: {
            webhook: {
              task_id: TASK_ID,
              configured: true,
              created_at: "2023-11-14T22:13:20Z",
              last_triggered_at: null,
            },
            token,
            path: `/task-webhooks/${token}`,
          },
        };
      },
      [`DELETE ${BASE}/tasks/${TASK_ID}/webhook`]: () => {
        current = { ...(current ?? task()), webhook_configured: false };
        return {
          body: {
            task_id: TASK_ID,
            configured: false,
            created_at: null,
            last_triggered_at: null,
          },
        };
      },
    },
  });

  await app.press("id:settings-button");
  await app.waitFor("id:settings-tab-tasks");
  await app.press("id:settings-tab-tasks");
  await app.waitFor("id:task-name");
  await app.type("id:task-name", "Deploy watcher");
  await app.type("id:task-prompt", "Summarize deployment events");
  await app.press("id:task-schedule-kind");
  await app.waitFor("text:Webhook 触发");
  await app.press("text:Webhook 触发");
  await app.press("id:task-save");
  await app.waitFor(`id:task-row-${TASK_ID}`);
  await app.waitFor("id:task-webhook-card");

  const created = app
    .requests()
    .find((request) => request.method === "POST" && request.url === `${BASE}/tasks`);
  const body = JSON.parse(created?.body ?? "{}");
  expect(body.schedule_kind).toBe("webhook");
  expect(body.interval_minutes).toBeUndefined();

  await app.press("id:task-webhook-copy");
  expect(app.clipboard()).toContain(`${BASE}/task-webhooks/${token}`);

  await app.press(`id:task-webhook-manage-${TASK_ID}`);
  await app.waitUntil(
    () =>
      app
        .requests()
        .filter(
          (request) =>
            request.method === "POST" && request.url === `${BASE}/tasks/${TASK_ID}/webhook`,
        ).length >= 2,
  );
});

test("可以生成、复制并撤销任务分享链接", async () => {
  let shares: TaskShare[] = [];
  const app = await open("./App.tsx", {
    width: 1280,
    height: 800,
    platform: "macos",
    storage: {
      "auth.token": "test-token",
      "workspace.active_space": SPACE_ID,
    },
    network: workspace({
      [`GET ${BASE}/tasks`]: { body: [task()] },
      [`GET ${BASE}/tasks/${TASK_ID}/shares`]: () => ({ body: shares }),
      [`POST ${BASE}/tasks/${TASK_ID}/shares`]: () => {
        const share: TaskShare = {
          id: SHARE_ID,
          task_id: TASK_ID,
          expires_at: null,
          revoked_at: null,
          created_at: "2023-11-14T22:13:20Z",
        };
        shares = [share];
        return {
          status: 201,
          body: {
            share,
            token: SHARE_TOKEN,
            path: `/task-shares/${SHARE_TOKEN}`,
          },
        };
      },
      [`DELETE ${BASE}/task-shares/${SHARE_ID}`]: () => {
        const revoked: TaskShare = {
          ...(shares[0] ?? { id: SHARE_ID, task_id: TASK_ID }),
          revoked_at: "2023-11-15T22:13:20Z",
        };
        shares = [revoked];
        return { body: revoked };
      },
    }),
  });

  await app.press("id:settings-button");
  await app.waitFor("id:settings-tab-tasks");
  await app.press("id:settings-tab-tasks");
  await app.waitFor(`id:task-row-${TASK_ID}`);
  await app.press(`id:task-share-${TASK_ID}`);
  await app.waitFor("id:task-share-dialog");
  await app.press("id:task-share-create");
  await app.waitFor("id:task-share-link");
  await app.press("id:task-share-copy");
  expect(app.clipboard()).toContain(`${BASE}/task-shares/${SHARE_TOKEN}`);
  await app.press(`id:task-share-revoke-${SHARE_ID}`);
  await app.waitUntil(() =>
    app
      .requests()
      .some(
        (request) =>
          request.method === "DELETE" &&
          request.url === `${BASE}/task-shares/${SHARE_ID}`,
      ),
  );
});

test("可以通过分享链接导入任务并打开任务面板", async () => {
  let imported = false;
  const importedTask = task({ id: IMPORTED_ID, name: "Imported brief" });
  const app = await open("./App.tsx", {
    width: 1280,
    height: 800,
    platform: "macos",
    storage: {
      "auth.token": "test-token",
      "workspace.active_space": SPACE_ID,
    },
    network: workspace({
      [`GET ${BASE}/tasks`]: () => ({
        body: imported ? [importedTask] : [],
      }),
      [`POST ${BASE}/task-shares/${SHARE_TOKEN}/import`]: () => {
        imported = true;
        return { status: 201, body: importedTask };
      },
    }),
  });

  await app.press("id:import-share");
  await app.waitFor("id:import-share-dialog");
  await app.type(
    "id:import-share-input",
    `${BASE}/task-shares/${SHARE_TOKEN}`,
  );
  await app.press("id:import-share-confirm");
  await app.waitUntil(() =>
    app
      .requests()
      .some(
        (request) =>
          request.method === "POST" &&
          request.url === `${BASE}/task-shares/${SHARE_TOKEN}/import`,
      ),
  );
  await app.waitFor("id:settings-dialog");
  await app.waitFor(`id:task-row-${IMPORTED_ID}`);
});
