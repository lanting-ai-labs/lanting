import { expect, open, test } from "nsh/test";

import {
  MODELS,
  PROJECT_ALPHA,
  SESSION_ALPHA,
  SESSION_ALPHA_ID,
  USAGE_SUMMARY,
} from "./src/api-fixtures";
import type { Artifact } from "./src/api";

const BASE = "https://api.lanting.example";
const SPACE_ID = "00000000-0000-0000-0000-0000000009f1";
const USER_ID = "00000000-0000-0000-0000-0000000009f2";
const MESSAGE_ID = "00000000-0000-0000-0000-0000000009b1";
const ARTIFACT_ID = "00000000-0000-0000-0000-0000000009a1";

test("助手消息可以保存到画布并继续编辑版本", async () => {
  let current: Artifact | null = null;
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
          tenant_id: "00000000-0000-0000-0000-0000000009f0",
          memberships: [{ space_id: SPACE_ID, space_name: "General", role: "owner" }],
          preferences: {},
        },
      },
      [`GET ${BASE}/sessions`]: { body: [SESSION_ALPHA] },
      [`GET ${BASE}/sessions/${SESSION_ALPHA_ID}/messages?limit=200`]: {
        body: [
          {
            id: MESSAGE_ID,
            session_id: SESSION_ALPHA_ID,
            role: "assistant",
            parts: [{ type: "text", text: "# Release plan\n\nFirst draft" }],
          },
        ],
      },
      [`GET ${BASE}/sessions/${SESSION_ALPHA_ID}/feedback`]: { body: [] },
      [`GET ${BASE}/sessions/${SESSION_ALPHA_ID}/artifacts`]: {
        body: current ? [current] : [],
      },
      [`GET ${BASE}/projects`]: { body: [PROJECT_ALPHA] },
      [`GET ${BASE}/models`]: { body: MODELS },
      [`GET ${BASE}/usage`]: { body: USAGE_SUMMARY },
      [`POST ${BASE}/sessions/${SESSION_ALPHA_ID}/artifacts`]: (request) => {
        const body = JSON.parse(request.body ?? "{}");
        current = {
          id: ARTIFACT_ID,
          session_id: SESSION_ALPHA_ID,
          message_id: body.message_id,
          title: body.title,
          kind: body.kind,
          language: body.language,
          content: body.content,
          version: 1,
        };
        return { status: 201, body: current };
      },
      [`PATCH ${BASE}/artifacts/${ARTIFACT_ID}`]: (request) => {
        const body = JSON.parse(request.body ?? "{}");
        current = {
          ...(current as Artifact),
          ...body,
          version: 2,
        };
        return { body: current };
      },
    },
  });

  await app.waitFor(`id:canvas-message-${MESSAGE_ID}`);
  await app.press(`id:canvas-message-${MESSAGE_ID}`);
  await app.waitFor("id:canvas-dialog");
  await app.waitFor("id:artifact-title-input");

  const created = app
    .requests()
    .find((request) => request.method === "POST" && request.url.endsWith("/artifacts"));
  const createdBody = JSON.parse(created?.body ?? "{}");
  expect(createdBody.message_id).toBe(MESSAGE_ID);
  expect(createdBody.content).toContain("First draft");

  await app.clear("id:artifact-title-input");
  await app.type("id:artifact-title-input", "Edited release plan");
  await app.press("id:artifact-save");
  await app.waitFor("text:已保存为版本 2");
  await app.press("id:artifact-copy");
  await app.waitFor("text:画布内容已复制");
  expect(app.clipboardItem()?.text).toContain("First draft");
});
