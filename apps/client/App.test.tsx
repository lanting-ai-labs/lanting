import { expect, open, test } from "nsh/test";

import {
  FAILED_TOOL_RESULT_FRAME,
  MESSAGE_DELTA_FRAME,
  RUN_COMPLETED_FRAME,
  RUN_ID,
  RUN_STARTED_FRAME,
  SESSION_ID,
} from "./src/gateway-frames";

const SESSIONS_URL = "GET https://api.lanting.example/sessions";
const CREATE_RUN_URL = `POST https://api.lanting.example/sessions/${SESSION_ID}/runs`;
const EVENTS_URL = `GET https://api.lanting.example/runs/${RUN_ID}/events?from_seq=0`;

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
  // run.completed ends the stream: the stop button gives way to send again.
  await app.waitFor("id:send-message");
  expect(app.shows("id:stop-run")).toBe(false);
  expect(requests).toEqual([CREATE_RUN_URL]);
  expect(app.texts()).toContain("hi");
  expect(app.texts()).toContain("hello");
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
  await app.waitFor("id:send-message");

  expect(app.texts()).toContain("tool.result · call_1 · 失败");
});
