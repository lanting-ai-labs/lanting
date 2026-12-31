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
import {
  RUN_COMPLETED_FRAME,
  RUN_ID,
  RUN_STARTED_FRAME,
} from "./src/gateway-frames";

const BASE = "https://api.lanting.example";
const SPACE_ID = "00000000-0000-0000-0000-0000000008f1";
const USER_ID = "00000000-0000-0000-0000-0000000008f2";

type Routes = Record<
  string,
  StubResponse | ((request: StubRequest) => StubResponse | Promise<StubResponse>)
>;

function workspace(draft: () => string, overrides: Routes = {}): Routes {
  const draftBody = () => ({
    session_id: SESSION_ALPHA_ID,
    text: draft(),
    updated_at: draft() ? "2023-11-14T22:13:20Z" : null,
  });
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
    [`GET ${BASE}/sessions`]: { body: [SESSION_ALPHA, SESSION_BETA] },
    [`GET ${BASE}/sessions/${SESSION_ALPHA_ID}/messages?limit=200`]: { body: [] },
    [`GET ${BASE}/sessions/${SESSION_BETA_ID}/messages?limit=200`]: { body: [] },
    [`GET ${BASE}/sessions/${SESSION_ALPHA_ID}/feedback`]: { body: [] },
    [`GET ${BASE}/sessions/${SESSION_BETA_ID}/feedback`]: { body: [] },
    [`GET ${BASE}/sessions/${SESSION_ALPHA_ID}/draft`]: () => ({ body: draftBody() }),
    [`PUT ${BASE}/sessions/${SESSION_ALPHA_ID}/draft`]: (request: StubRequest) => {
      const text = String(JSON.parse(request.body ?? "{}").text ?? "");
      return {
        body: {
          session_id: SESSION_ALPHA_ID,
          text,
          updated_at: text ? "2023-11-14T22:13:20Z" : null,
        },
      };
    },
    [`GET ${BASE}/sessions/${SESSION_BETA_ID}/draft`]: {
      body: { session_id: SESSION_BETA_ID, text: "", updated_at: null },
    },
    [`PUT ${BASE}/sessions/${SESSION_BETA_ID}/draft`]: (request: StubRequest) => ({
      body: {
        session_id: SESSION_BETA_ID,
        text: String(JSON.parse(request.body ?? "{}").text ?? ""),
        updated_at: "2023-11-14T22:13:20Z",
      },
    }),
    [`GET ${BASE}/projects`]: { body: [PROJECT_ALPHA] },
    [`GET ${BASE}/models`]: { body: MODELS },
    [`GET ${BASE}/usage`]: { body: USAGE_SUMMARY },
    ...overrides,
  };
}

test("每个会话的草稿会落盘并在重新打开后恢复", async () => {
  let savedDraft = "";
  const network = workspace(
    () => savedDraft,
    {
      [`PUT ${BASE}/sessions/${SESSION_ALPHA_ID}/draft`]: (request: StubRequest) => {
        savedDraft = String(JSON.parse(request.body ?? "{}").text ?? "");
        return {
          body: {
            session_id: SESSION_ALPHA_ID,
            text: savedDraft,
            updated_at: savedDraft ? "2023-11-14T22:13:20Z" : null,
          },
        };
      },
    },
  );

  const first = await open("./App.tsx", {
    width: 1280,
    height: 800,
    platform: "macos",
    storage: {
      "auth.token": "test-token",
      "workspace.active_space": SPACE_ID,
    },
    network,
  });

  await first.waitFor(`id:session-row-${SESSION_ALPHA_ID}`);
  await first.type("id:message-input", "alpha unfinished draft");
  await first.press(`id:session-title-${SESSION_BETA_ID}`);
  await first.waitUntil(() => savedDraft === "alpha unfinished draft");

  const put = first
    .requests()
    .find(
      (request) =>
        request.method === "PUT" &&
        request.url === `${BASE}/sessions/${SESSION_ALPHA_ID}/draft`,
    );
  expect(JSON.parse(put?.body ?? "{}")).toEqual({ text: "alpha unfinished draft" });

  const second = await open("./App.tsx", {
    width: 1280,
    height: 800,
    platform: "macos",
    storage: {
      "auth.token": "test-token",
      "workspace.active_space": SPACE_ID,
    },
    network,
  });
  await second.waitFor(`id:session-row-${SESSION_ALPHA_ID}`);
  await second.waitUntil(
    () => second.value("id:message-input") === "alpha unfinished draft",
  );
  expect(second.value("id:message-input")).toBe("alpha unfinished draft");
});

test("生成中的消息会排队并在当前回复完成后自动发送", async () => {
  const runBodies: Record<string, unknown>[] = [];
  let eventReads = 0;
  const app = await open("./App.tsx", {
    width: 1280,
    height: 800,
    platform: "macos",
    storage: {
      "auth.token": "test-token",
      "workspace.active_space": SPACE_ID,
    },
    network: workspace(() => "", {
      [`POST ${BASE}/sessions/${SESSION_ALPHA_ID}/runs`]: (request: StubRequest) => {
        runBodies.push(JSON.parse(request.body ?? "{}"));
        return {
          status: 201,
          body: { id: RUN_ID, session_id: SESSION_ALPHA_ID, status: "queued" },
        };
      },
      [`GET ${BASE}/runs/${RUN_ID}/events?from_seq=0`]: () => {
        eventReads += 1;
        return {
          headers: { "content-type": "text/event-stream" },
          body: eventReads === 1 ? RUN_STARTED_FRAME : RUN_COMPLETED_FRAME,
          ...(eventReads === 1
            ? { parts: [{ body: RUN_COMPLETED_FRAME, delay: 450 }] }
            : {}),
        };
      },
    }),
  });

  await app.waitFor(`id:session-row-${SESSION_ALPHA_ID}`);
  await app.type("id:message-input", "first request");
  await app.press("id:send-message");
  await app.waitFor("id:stop-run");

  await app.type("id:message-input", "queued follow-up");
  await app.waitFor("id:queue-message");
  await app.press("id:queue-message");
  await app.waitFor("id:message-queue");
  expect(app.value("id:message-input")).toBe("");

  await app.waitUntil(() => runBodies.length === 2);
  expect(runBodies[0]?.input).toEqual({ type: "text", text: "first request" });
  expect(runBodies[1]?.input).toEqual({
    type: "text",
    text: "queued follow-up",
  });
  await app.waitUntil(() => !app.shows("id:message-queue"));
  await app.waitFor("id:voice-mode");
});

test("停止当前回复后可以保留队列并手动继续发送", async () => {
  const runBodies: Record<string, unknown>[] = [];
  let eventReads = 0;
  const app = await open("./App.tsx", {
    width: 1280,
    height: 800,
    platform: "macos",
    storage: {
      "auth.token": "test-token",
      "workspace.active_space": SPACE_ID,
    },
    network: workspace(() => "", {
      [`POST ${BASE}/sessions/${SESSION_ALPHA_ID}/runs`]: (request: StubRequest) => {
        runBodies.push(JSON.parse(request.body ?? "{}"));
        return {
          status: 201,
          body: { id: RUN_ID, session_id: SESSION_ALPHA_ID, status: "queued" },
        };
      },
      [`GET ${BASE}/runs/${RUN_ID}/events?from_seq=0`]: () => {
        eventReads += 1;
        return {
          headers: { "content-type": "text/event-stream" },
          body: eventReads === 1 ? RUN_STARTED_FRAME : RUN_COMPLETED_FRAME,
          ...(eventReads === 1
            ? { parts: [{ body: RUN_COMPLETED_FRAME, delay: 5000 }] }
            : {}),
        };
      },
      [`POST ${BASE}/runs/${RUN_ID}/cancel`]: {
        body: { id: RUN_ID, session_id: SESSION_ALPHA_ID, status: "cancelled" },
      },
    }),
  });

  await app.waitFor(`id:session-row-${SESSION_ALPHA_ID}`);
  await app.type("id:message-input", "long request");
  await app.press("id:send-message");
  await app.waitFor("id:stop-run");
  await app.type("id:message-input", "after stop");
  await app.press("id:queue-message");
  await app.waitFor("id:message-queue");
  await app.press("id:stop-run");
  await app.waitFor("id:resume-queue");
  await app.press("id:resume-queue");
  await app.waitUntil(() => runBodies.length === 2);
  expect(runBodies[1]?.input).toEqual({ type: "text", text: "after stop" });
  await app.waitFor("id:voice-mode");
});

test("未配置工具步数偏好时默认请求不限制", async () => {
  const runBodies: Record<string, unknown>[] = [];
  const network = workspace(
    () => "",
    {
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
      [`POST ${BASE}/sessions/${SESSION_ALPHA_ID}/runs`]: (request: StubRequest) => {
        runBodies.push(JSON.parse(request.body ?? "{}"));
        return {
          status: 201,
          body: { id: RUN_ID, session_id: SESSION_ALPHA_ID, status: "queued" },
        };
      },
      [`GET ${BASE}/runs/${RUN_ID}/events?from_seq=0`]: {
        headers: { "content-type": "text/event-stream" },
        body: RUN_COMPLETED_FRAME,
      },
    },
  );
  const app = await open("./App.tsx", {
    width: 1280,
    height: 800,
    platform: "macos",
    storage: {
      "auth.token": "test-token",
      "workspace.active_space": SPACE_ID,
    },
    network,
  });

  await app.waitFor(`id:session-row-${SESSION_ALPHA_ID}`);
  await app.type("id:message-input", "run a long tool loop");
  await app.press("id:send-message");
  await app.waitUntil(() => runBodies.length === 1);
  expect(runBodies[0]?.max_steps).toBe(0);
});

test("选择绑定了本机文件夹的项目后 run 携带 workspace_root", async () => {
  const runBodies: Record<string, unknown>[] = [];
  const localPath = "/home/member/code/lanting-demo";
  const projectKey = `${BASE}|${USER_ID}|${PROJECT_ALPHA.id}`;
  const network = workspace(
    () => "",
    {
      [`GET ${BASE}/me`]: {
        body: {
          user_id: USER_ID,
          email: "member@example.invalid",
          display_name: "Member",
          tenant_id: "00000000-0000-0000-0000-0000000008f0",
          memberships: [
            { space_id: SPACE_ID, space_name: "General", role: "owner" },
          ],
          preferences: {},
        },
      },
      [`GET ${BASE}/sessions?project_id=${PROJECT_ALPHA.id}`]: { body: [] },
      [`POST ${BASE}/sessions`]: {
        status: 201,
        body: SESSION_ALPHA,
      },
      [`POST ${BASE}/sessions/${SESSION_ALPHA_ID}/runs`]: (
        request: StubRequest,
      ) => {
        runBodies.push(JSON.parse(request.body ?? "{}"));
        return {
          status: 201,
          body: { id: RUN_ID, session_id: SESSION_ALPHA_ID, status: "queued" },
        };
      },
      [`GET ${BASE}/runs/${RUN_ID}/events?from_seq=0`]: {
        headers: { "content-type": "text/event-stream" },
        body: RUN_COMPLETED_FRAME,
      },
    },
  );
  const app = await open("./App.tsx", {
    width: 1280,
    height: 800,
    platform: "web",
    storage: {
      "auth.token": "test-token",
      "workspace.active_space": SPACE_ID,
      "client.config": JSON.stringify({
        localProjects: {
          [projectKey]: { path: localPath, name: "lanting-demo" },
        },
      }),
    },
    network,
  });

  await app.waitFor("id:project-trigger");
  await app.press("id:project-trigger");
  await app.press("text:研究项目");
  await app.waitUntil(() =>
    app
      .requests()
      .some(
        (request) =>
          request.url ===
          `${BASE}/sessions?project_id=${PROJECT_ALPHA.id}`,
      ),
  );
  await app.type("id:message-input", "inspect the project");
  await app.press("id:send-message");
  await app.waitUntil(() => runBodies.length === 1);
  expect(runBodies[0]?.workspace_root).toBe(localPath);
});
