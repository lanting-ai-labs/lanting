import { expect, open, test } from "nsh/test";

import {
  CONTEXT_COMPACTED_FRAME,
  FAILED_TOOL_RESULT_FRAME,
  MESSAGE_DELTA_FRAME,
  RUN_COMPLETED_FRAME,
  RUN_ID,
  RUN_STARTED_FRAME,
  SESSION_ID,
  TOOL_CALL_FRAME,
} from "./src/gateway-frames";

const SESSIONS_URL = "GET https://api.lanting.example/sessions";
const CREATE_RUN_URL = `POST https://api.lanting.example/sessions/${SESSION_ID}/runs`;
const EVENTS_URL = `GET https://api.lanting.example/runs/${RUN_ID}/events?from_seq=0`;
const MESSAGES_URL = `GET https://api.lanting.example/sessions/${SESSION_ID}/messages?limit=200`;

/** A session in the sidebar and a run the client will subscribe to. */
function routes(events: { body: string; parts?: { body: string; delay?: number }[] }) {
  return {
    [SESSIONS_URL]: { body: [{ id: SESSION_ID, title: "已有会话" }] },
    [CREATE_RUN_URL]: {
      status: 201,
      body: { id: RUN_ID, session_id: SESSION_ID, status: "queued" },
    },
    [EVENTS_URL]: {
      headers: { "content-type": "text/event-stream" },
      ...events,
    },
  };
}

test("按网关真实信封流式渲染回复", async () => {
  const requests: string[] = [];
  const app = await open("./App.tsx", {
    storage: { "auth.token": "test-token" },
    network: {
      ...routes({
        // The three frames the gateway pins, streamed as the gateway sends
        // them: the envelope (`run_id` / `seq` / `kind` / `created_at`).
        body: RUN_STARTED_FRAME,
        parts: [
          { body: MESSAGE_DELTA_FRAME, delay: 30 },
          { body: RUN_COMPLETED_FRAME, delay: 30 },
        ],
      }),
      [CREATE_RUN_URL]: (request) => {
        requests.push(`${request.method} ${request.url}`);
        return {
          status: 201,
          body: { id: RUN_ID, session_id: SESSION_ID, status: "queued" },
        };
      },
    },
  });

  expect(app.texts()).toContain("已有会话");

  await app.type("id:message-input", "hi");
  await app.press("id:send-message");
  // The delta arrives inside the envelope and is rendered as the reply.
  await app.waitFor("text:hello");
  // run.completed ends the stream: the stop button gives way to the empty-state voice action.
  await app.waitFor("id:voice-mode");
  expect(app.shows("id:stop-run")).toBe(false);
  expect(requests).toEqual([CREATE_RUN_URL]);
  expect(app.texts()).toContain("hi");
  expect(app.texts()).toContain("hello");
});

test("run 完成后刷新自动生成的会话标题", async () => {
  let sessionLoads = 0;
  const app = await open("./App.tsx", {
    storage: { "auth.token": "test-token" },
    network: {
      ...routes({ body: RUN_STARTED_FRAME + RUN_COMPLETED_FRAME }),
      [SESSIONS_URL]: () => {
        sessionLoads += 1;
        return {
          body: [
            {
              id: SESSION_ID,
              title: sessionLoads === 1 ? "" : "Future 调度与线程模型",
            },
          ],
        };
      },
    },
  });

  await app.type("id:message-input", "解释 Rust 异步运行时");
  await app.press("id:send-message");
  await app.waitFor("id:voice-mode");
  await app.waitUntil(() =>
    app.texts().some((text) => text.includes("Future 调度与线程模型")),
  );
  expect(sessionLoads).toBeGreaterThanOrEqual(2);
});

test("context.compacted 显示上下文压缩提示", async () => {
  const app = await open("./App.tsx", {
    storage: { "auth.token": "test-token" },
    network: routes({
      body: RUN_STARTED_FRAME + CONTEXT_COMPACTED_FRAME + RUN_COMPLETED_FRAME,
    }),
  });

  await app.type("id:message-input", "hi");
  await app.press("id:send-message");
  await app.waitFor("id:context-compacted-notice");
  expect(app.texts()).toContain(
    "上下文已压缩：省略 6 条较早消息（估算 1200 / 8192 tokens）",
  );
});

test("tool_result 的 is_error 渲染成失败提示", async () => {
  const app = await open("./App.tsx", {
    storage: { "auth.token": "test-token" },
    network: routes({
      body: RUN_STARTED_FRAME + FAILED_TOOL_RESULT_FRAME + RUN_COMPLETED_FRAME,
    }),
  });

  await app.type("id:message-input", "hi");
  await app.press("id:send-message");
  await app.waitFor("id:voice-mode");

  expect(app.texts()).toContain("call_1");
  expect(app.texts()).toContain("失败");
});

test("实时 tool_call 与 tool_result 会配对成 Shell 步骤", async () => {
  const successResult =
    "id: 3\nevent: tool.result\ndata: " +
    '{"run_id":"00000000-0000-0000-0000-00000000000d","seq":3,"kind":{"type":"tool_result","id":"call_1","content":"/workspace","is_error":false},"created_at":"2023-11-14T22:13:20Z"}' +
    "\n\n";
  const app = await open("./App.tsx", {
    storage: { "auth.token": "test-token" },
    network: routes({
      body: RUN_STARTED_FRAME + TOOL_CALL_FRAME + successResult + RUN_COMPLETED_FRAME,
    }),
  });

  await app.type("id:message-input", "run pwd");
  await app.press("id:send-message");
  await app.waitFor("text:pwd");
  await app.press("id:tool-toggle-tool-call-call_1");
  await app.waitFor("text:Shell");
  await app.waitFor("text:$ pwd");
  await app.waitFor("text:/workspace");
});

test("需要审批的工具调用显示批准与拒绝按钮", async () => {
  let status = "pending";
  const approval = () => ({
    id: "approval-1",
    run_id: RUN_ID,
    tool_call_id: "call_1",
    tool_name: "computer_exec",
    args: { command: "pwd" },
    status,
  });
  const app = await open("./App.tsx", {
    storage: { "auth.token": "test-token" },
    network: {
      ...routes({
        body: RUN_STARTED_FRAME + TOOL_CALL_FRAME,
        parts: [{ body: RUN_COMPLETED_FRAME, delay: 800 }],
      }),
      [`GET https://api.lanting.example/runs/${RUN_ID}/approvals`]: () => ({
        body: [approval()],
      }),
      "POST https://api.lanting.example/approvals/approval-1": (request) => {
        status = JSON.parse(request.body ?? "{}").decision;
        return { body: approval() };
      },
    },
  });

  await app.type("id:message-input", "run pwd");
  await app.press("id:send-message");
  await app.waitFor("id:approval-card-approval-1");
  expect(app.shows("id:approval-approve-approval-1")).toBe(true);
  expect(app.shows("id:approval-deny-approval-1")).toBe(true);
  await app.press("id:approval-approve-approval-1");
  await app.waitFor("id:voice-mode");

  const decision = app
    .requests()
    .find((request) => request.method === "POST" && request.url.endsWith("/approvals/approval-1"));
  expect(JSON.parse(decision?.body ?? "{}")).toEqual({ decision: "approved" });
});

test("助手文件卡片可申请短期下载并打开网关附件地址", async () => {
  const fileId = "00000000-0000-0000-0000-000000000123";
  const exportPath = "/file-exports/download-token";
  const app = await open("./App.tsx", {
    storage: { "auth.token": "test-token" },
    network: {
      ...routes({ body: "" }),
      [MESSAGES_URL]: {
        body: [
          {
            id: "message-with-file",
            session_id: SESSION_ID,
            role: "assistant",
            parts: [
              {
                type: "file",
                name: "report.pdf",
                mime: "application/pdf",
                url: `/files/${fileId}`,
              },
            ],
          },
        ],
      },
      [`POST https://api.lanting.example/files/${fileId}/exports`]: {
        status: 201,
        body: {
          file_id: fileId,
          filename: "report.pdf",
          mime: "application/pdf",
          path: exportPath,
          expires_at: "2023-11-14T22:18:20Z",
        },
      },
    },
  });

  await app.waitFor(`id:download-attachment-${fileId}`);
  await app.press(`id:download-attachment-${fileId}`);
  await app.waitUntil(() =>
    app.openedUrls().includes(`https://api.lanting.example${exportPath}`),
  );

  expect(app.texts()).toContain("已打开下载：report.pdf");
  expect(
    app.requests().some(
      (request) =>
        request.method === "POST" &&
        request.url ===
          `https://api.lanting.example/files/${fileId}/exports`,
    ),
  ).toBe(true);
});

test("思考过程与工具调用默认折叠，点击后展开", async () => {
  const app = await open("./App.tsx", {
    storage: { "auth.token": "test-token" },
    network: {
      [SESSIONS_URL]: { body: [{ id: SESSION_ID, title: "已有会话" }] },
      [`GET https://api.lanting.example/sessions/${SESSION_ID}/messages?limit=200`]: {
        body: [
          {
            id: "assistant-1",
            session_id: SESSION_ID,
            role: "assistant",
            parts: [
              { type: "reasoning", text: "先分析风险" },
              {
                type: "tool_call",
                id: "call-1",
                name: "computer_exec",
                args: { command: "pwd" },
              },
              {
                type: "tool_result",
                id: "call-1",
                content: "/workspace",
                is_error: false,
              },
              { type: "text", text: "完成" },
            ],
          },
        ],
      },
    },
  });

  await app.waitFor("text:执行过程 · 2 步");
  expect(app.texts()).toContain("🛠️");
  expect(app.texts()).toContain("已完成");
  expect(app.shows("text:先分析风险")).toBe(false);
  expect(app.shows("text:/workspace")).toBe(false);
  await app.press("id:tool-group-toggle-tool-group:assistant-1:reasoning:0:assistant-1:call:call-1:1");
  await app.waitFor("text:思考过程");
  await app.press("id:tool-toggle-assistant-1:call:call-1:1");
  await app.waitFor("text:Shell");
  await app.waitFor("text:$ pwd");
  await app.waitFor("text:/workspace");
  await app.press("id:tool-toggle-assistant-1:reasoning:0");
  await app.waitFor("text:思考日志");
  await app.waitFor("text:先分析风险");
  expect(app.shows("id:tool-detail-assistant-1:reasoning:0")).toBe(true);
  expect(app.shows("text:Shell")).toBe(false);
});
