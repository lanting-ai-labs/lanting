import { expect, open, test } from "nsh/test";

import {
  MODELS,
  PROJECT_ALPHA,
  SESSION_ALPHA,
  SESSION_ALPHA_ID,
  USAGE_SUMMARY,
} from "./src/api-fixtures";
import {
  RUN_COMPLETED_FRAME,
  RUN_ID,
  RUN_STARTED_FRAME,
} from "./src/gateway-frames";

const BASE = "https://api.lanting.example";
const SPACE_ID = "00000000-0000-0000-0000-0000000007f1";
const USER_ID = "00000000-0000-0000-0000-0000000007f2";
const TEMP_ID = "00000000-0000-0000-0000-0000000007a1";
const USER_MESSAGE_ID = "00000000-0000-0000-0000-0000000007b1";
const ASSISTANT_MESSAGE_ID = "00000000-0000-0000-0000-0000000007b2";

function workspace(overrides: Record<string, unknown> = {}) {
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
    [`GET ${BASE}/sessions`]: { body: [] },
    [`GET ${BASE}/projects`]: { body: [PROJECT_ALPHA] },
    [`GET ${BASE}/models`]: { body: MODELS },
    [`GET ${BASE}/usage`]: { body: USAGE_SUMMARY },
    ...overrides,
  };
}

test("临时会话和文本附件会随请求发送", async () => {
  const app = await open("./App.tsx", {
    width: 1280,
    height: 800,
    platform: "macos",
    storage: {
      "auth.token": "test-token",
      "workspace.active_space": SPACE_ID,
    },
    network: workspace({
      [`POST ${BASE}/sessions`]: {
        status: 201,
        body: {
          id: TEMP_ID,
          title: "",
          pinned: false,
          archived: false,
          temporary: true,
          project_id: null,
        },
      },
      [`GET ${BASE}/sessions/${TEMP_ID}/messages?limit=200`]: { body: [] },
      [`GET ${BASE}/sessions/${TEMP_ID}/feedback`]: { body: [] },
      [`POST ${BASE}/sessions/${TEMP_ID}/runs`]: {
        status: 201,
        body: { id: RUN_ID, session_id: TEMP_ID, status: "queued" },
      },
      [`GET ${BASE}/runs/${RUN_ID}/events?from_seq=0`]: {
        headers: { "content-type": "text/event-stream" },
        body: RUN_STARTED_FRAME + RUN_COMPLETED_FRAME,
      },
    }),
  });

  app.onPick(() => [
    {
      name: "notes.txt",
      type: "text/plain",
      data: new TextEncoder().encode("attachment marker"),
    },
  ]);
  await app.press("id:new-temporary-session");
  await app.waitFor(`id:session-title-${TEMP_ID}`);
  expect(app.texts().some((text) => text.includes("临时 ·"))).toBe(true);
  await app.press("id:composer-tools-toggle");
  await app.press("id:attach-file");
  await app.waitFor("id:pending-attachment-0");
  expect(app.texts()).toContain("notes.txt");
  await app.type("id:message-input", "summarize this");
  await app.press("id:send-message");
  await app.waitFor("id:voice-mode");

  const createSession = app
    .requests()
    .find((request) => request.method === "POST" && request.url === `${BASE}/sessions`);
  expect(JSON.parse(createSession?.body ?? "{}").temporary).toBe(true);

  const createRun = app
    .requests()
    .find(
      (request) =>
        request.method === "POST" &&
        request.url === `${BASE}/sessions/${TEMP_ID}/runs`,
    );
  const body = JSON.parse(createRun?.body ?? "{}");
  expect(body.input).toEqual({ type: "text", text: "summarize this" });
  expect(body.attachments).toEqual([
    {
      type: "text",
      name: "notes.txt",
      mime: "text/plain",
      text: "attachment marker",
    },
  ]);
});

test("消息可以复制、点赞并写入反馈接口", async () => {
  const messages = [
    {
      id: USER_MESSAGE_ID,
      session_id: SESSION_ALPHA_ID,
      role: "user",
      parts: [{ type: "text", text: "question" }],
    },
    {
      id: ASSISTANT_MESSAGE_ID,
      session_id: SESSION_ALPHA_ID,
      role: "assistant",
      parts: [{ type: "text", text: "answer text" }],
    },
  ];
  const app = await open("./App.tsx", {
    width: 1280,
    height: 800,
    platform: "macos",
    storage: {
      "auth.token": "test-token",
      "workspace.active_space": SPACE_ID,
    },
    network: workspace({
      [`GET ${BASE}/sessions`]: { body: [SESSION_ALPHA] },
      [`GET ${BASE}/sessions/${SESSION_ALPHA_ID}/messages?limit=200`]: { body: messages },
      [`GET ${BASE}/sessions/${SESSION_ALPHA_ID}/feedback`]: { body: [] },
      [`PUT ${BASE}/messages/${ASSISTANT_MESSAGE_ID}/feedback`]: {
        body: {
          message_id: ASSISTANT_MESSAGE_ID,
          rating: "up",
          reason: "",
        },
      },
    }),
  });

  await app.waitFor("text:answer text");
  await app.press(`id:copy-message-${ASSISTANT_MESSAGE_ID}`);
  await app.waitFor("text:消息已复制");
  expect(app.clipboardItem()?.text).toBe("answer text");

  await app.press(`id:feedback-up-${ASSISTANT_MESSAGE_ID}`);
  await app.waitUntil(() =>
    app
      .requests()
      .some(
        (request) =>
          request.method === "PUT" &&
          request.url === `${BASE}/messages/${ASSISTANT_MESSAGE_ID}/feedback`,
      ),
  );
  await app.waitFor(`text:已赞`);
  await app.waitFor(`text:已记录反馈：这个回复有帮助`);
  const feedback = app
    .requests()
    .find((request) => request.method === "PUT");
  expect(JSON.parse(feedback?.body ?? "{}")).toEqual({ rating: "up", reason: "" });
});

test("重新生成会创建分支会话并复用上一条用户消息", async () => {
  const branchId = "00000000-0000-0000-0000-0000000007a2";
  const messages = [
    {
      id: USER_MESSAGE_ID,
      session_id: SESSION_ALPHA_ID,
      role: "user",
      parts: [{ type: "text", text: "original question" }],
    },
    {
      id: ASSISTANT_MESSAGE_ID,
      session_id: SESSION_ALPHA_ID,
      role: "assistant",
      parts: [{ type: "text", text: "old answer" }],
    },
  ];
  const app = await open("./App.tsx", {
    width: 1280,
    height: 800,
    platform: "macos",
    storage: {
      "auth.token": "test-token",
      "workspace.active_space": SPACE_ID,
    },
    network: workspace({
      [`GET ${BASE}/sessions`]: { body: [SESSION_ALPHA] },
      [`GET ${BASE}/sessions/${SESSION_ALPHA_ID}/messages?limit=200`]: { body: messages },
      [`GET ${BASE}/sessions/${SESSION_ALPHA_ID}/feedback`]: { body: [] },
      [`POST ${BASE}/sessions/${SESSION_ALPHA_ID}/branches`]: {
        status: 201,
        body: {
          session: {
            id: branchId,
            title: SESSION_ALPHA.title,
            pinned: false,
            archived: false,
            temporary: false,
            project_id: null,
          },
          run: { id: RUN_ID, session_id: branchId, status: "queued" },
        },
      },
      [`GET ${BASE}/sessions/${branchId}/messages?limit=200`]: { body: [] },
      [`GET ${BASE}/sessions/${branchId}/feedback`]: { body: [] },
      [`GET ${BASE}/runs/${RUN_ID}/events?from_seq=0`]: {
        headers: { "content-type": "text/event-stream" },
        body: RUN_STARTED_FRAME + RUN_COMPLETED_FRAME,
      },
    }),
  });

  await app.waitFor("text:old answer");
  await app.press(`id:regenerate-message-${ASSISTANT_MESSAGE_ID}`);
  await app.waitUntil(() =>
    app
      .requests()
      .some(
        (request) =>
          request.method === "POST" &&
          request.url === `${BASE}/sessions/${SESSION_ALPHA_ID}/branches`,
      ),
  );
  const branch = app
    .requests()
    .find((request) => request.url.endsWith("/branches"));
  expect(JSON.parse(branch?.body ?? "{}")).toEqual({
    before_message_id: USER_MESSAGE_ID,
    input: { type: "text", text: "original question" },
  });
});

test("同一会话内通过分支切换器在 1/2 之间切换且不新增侧栏会话", async () => {
  const branchId = "00000000-0000-0000-0000-0000000007a3";
  const family = [
    {
      id: SESSION_ALPHA_ID,
      title: SESSION_ALPHA.title,
      parent_session_id: null,
      branch_point_message_id: null,
      branch_point_index: null,
    },
    {
      id: branchId,
      title: SESSION_ALPHA.title,
      parent_session_id: SESSION_ALPHA_ID,
      branch_point_message_id: USER_MESSAGE_ID,
      branch_point_index: 1,
    },
  ];
  const app = await open("./App.tsx", {
    width: 1280,
    height: 800,
    platform: "macos",
    storage: {
      "auth.token": "test-token",
      "workspace.active_space": SPACE_ID,
    },
    network: workspace({
      [`GET ${BASE}/sessions`]: { body: [SESSION_ALPHA] },
      [`GET ${BASE}/sessions/${SESSION_ALPHA_ID}/messages?limit=200`]: {
        body: [
          {
            id: USER_MESSAGE_ID,
            session_id: SESSION_ALPHA_ID,
            role: "user",
            parts: [{ type: "text", text: "original question" }],
          },
          {
            id: ASSISTANT_MESSAGE_ID,
            session_id: SESSION_ALPHA_ID,
            role: "assistant",
            parts: [{ type: "text", text: "old answer" }],
          },
        ],
      },
      [`GET ${BASE}/sessions/${SESSION_ALPHA_ID}/feedback`]: { body: [] },
      [`GET ${BASE}/sessions/${SESSION_ALPHA_ID}/family`]: { body: family },
      [`POST ${BASE}/sessions/${SESSION_ALPHA_ID}/branches`]: {
        status: 201,
        body: {
          session: {
            id: branchId,
            title: SESSION_ALPHA.title,
            pinned: false,
            archived: false,
            temporary: false,
            project_id: null,
          },
          run: { id: RUN_ID, session_id: branchId, status: "queued" },
        },
      },
      [`GET ${BASE}/sessions/${branchId}/family`]: { body: family },
      [`GET ${BASE}/sessions/${branchId}/messages?limit=200`]: {
        body: [
          {
            id: USER_MESSAGE_ID,
            session_id: branchId,
            role: "user",
            parts: [{ type: "text", text: "original question" }],
          },
          {
            id: ASSISTANT_MESSAGE_ID,
            session_id: branchId,
            role: "assistant",
            parts: [{ type: "text", text: "new answer" }],
          },
        ],
      },
      [`GET ${BASE}/sessions/${branchId}/feedback`]: { body: [] },
      [`GET ${BASE}/runs/${RUN_ID}/events?from_seq=0`]: {
        headers: { "content-type": "text/event-stream" },
        body: RUN_STARTED_FRAME + RUN_COMPLETED_FRAME,
      },
    }),
  });

  await app.waitFor("text:old answer");
  await app.press(`id:regenerate-message-${ASSISTANT_MESSAGE_ID}`);
  await app.waitFor("id:branch-indicator");
  await app.waitUntil(() => app.texts().includes("分支 2/2"));
  expect(app.shows(`id:session-row-${branchId}`)).toBe(false);
  expect(app.shows(`id:session-row-${SESSION_ALPHA_ID}`)).toBe(true);

  await app.press("id:branch-prev");
  await app.waitFor("text:old answer");
  await app.waitUntil(() => app.texts().includes("分支 1/2"));

  await app.press("id:branch-next");
  await app.waitFor("text:new answer");
  await app.waitUntil(() => app.texts().includes("分支 2/2"));
});

test("分享对话框生成、复制并撤销只读链接", async () => {
  const shareId = "00000000-0000-0000-0000-0000000007c1";
  let revoked = false;
  const share = () => ({
    id: shareId,
    session_id: SESSION_ALPHA_ID,
    expires_at: null,
    revoked_at: revoked ? "2023-11-14T22:13:20Z" : null,
    created_at: "2023-11-14T22:13:20Z",
  });
  const app = await open("./App.tsx", {
    width: 1280,
    height: 800,
    platform: "macos",
    storage: {
      "auth.token": "test-token",
      "workspace.active_space": SPACE_ID,
    },
    network: workspace({
      [`GET ${BASE}/sessions`]: { body: [SESSION_ALPHA] },
      [`GET ${BASE}/sessions/${SESSION_ALPHA_ID}/messages?limit=200`]: { body: [] },
      [`GET ${BASE}/sessions/${SESSION_ALPHA_ID}/feedback`]: { body: [] },
      [`GET ${BASE}/sessions/${SESSION_ALPHA_ID}/shares`]: {
        body: [share()],
      },
      [`POST ${BASE}/sessions/${SESSION_ALPHA_ID}/shares`]: () => {
        return {
          status: 201,
          body: {
            share: share(),
            token: "a".repeat(64),
            path: `/shares/${"a".repeat(64)}`,
          },
        };
      },
      [`DELETE ${BASE}/shares/${shareId}`]: () => {
        revoked = true;
        return { body: share() };
      },
    }),
  });

  await app.waitFor("id:share-session");
  await app.press("id:share-session");
  await app.waitFor("id:share-dialog");
  await app.press("id:share-create");
  await app.waitFor("id:share-copy");
  await app.press("id:share-copy");
  await app.waitFor("text:分享链接已复制");
  expect(app.clipboardItem()?.text).toBe(
    `${BASE}/shares/${"a".repeat(64)}`,
  );

  await app.press(`id:share-revoke-${shareId}`);
  await app.waitFor("text:链接已撤销");
  await app.waitFor("text:/已撤销/");
});

test("可以粘贴分享链接导入会话并继续查看", async () => {
  const token = "b".repeat(64);
  const importedId = "00000000-0000-0000-0000-0000000007c2";
  const imported = {
    id: importedId,
    title: "Imported conversation",
    pinned: false,
    archived: false,
    temporary: false,
    group_chat: false,
    project_id: null,
    created_at: "2023-11-14T22:13:20Z",
    updated_at: "2023-11-14T22:13:20Z",
  };
  let sessions = [SESSION_ALPHA];
  const app = await open("./App.tsx", {
    width: 1280,
    height: 800,
    platform: "macos",
    storage: {
      "auth.token": "test-token",
      "workspace.active_space": SPACE_ID,
    },
    network: workspace({
      [`GET ${BASE}/sessions`]: () => ({ body: sessions }),
      [`GET ${BASE}/sessions/${SESSION_ALPHA_ID}/messages?limit=200`]: {
        body: [],
      },
      [`POST ${BASE}/shares/${token}/fork`]: () => {
        sessions = [imported];
        return { status: 201, body: imported };
      },
      [`GET ${BASE}/sessions/${importedId}/messages?limit=200`]: {
        body: [
          {
            id: "shared-1",
            session_id: importedId,
            role: "user",
            parts: [{ type: "text", text: "shared question" }],
          },
          {
            id: "shared-2",
            session_id: importedId,
            role: "assistant",
            parts: [{ type: "text", text: "shared answer" }],
          },
        ],
      },
      [`GET ${BASE}/sessions/${importedId}/feedback`]: { body: [] },
    }),
  });

  await app.press("id:import-share");
  await app.waitFor("id:import-share-dialog");
  await app.type("id:import-share-input", `${BASE}/shares/${token}`);
  await app.press("id:import-share-confirm");
  await app.waitFor(`id:session-title-${importedId}`);
  await app.waitFor("text:shared answer");
  expect(app.texts()).toContain("Imported conversation");
  expect(
    app
      .requests()
      .some(
        (request) =>
          request.method === "POST" &&
          request.url === `${BASE}/shares/${token}/fork`,
      ),
  ).toBe(true);
});

test("PDF 附件以 base64 文档发送", async () => {
  const app = await open("./App.tsx", {
    width: 1280,
    height: 800,
    platform: "macos",
    storage: {
      "auth.token": "test-token",
      "workspace.active_space": SPACE_ID,
    },
    network: workspace({
      [`GET ${BASE}/sessions`]: { body: [SESSION_ALPHA] },
      [`GET ${BASE}/sessions/${SESSION_ALPHA_ID}/messages?limit=200`]: { body: [] },
      [`GET ${BASE}/sessions/${SESSION_ALPHA_ID}/feedback`]: { body: [] },
      [`POST ${BASE}/sessions/${SESSION_ALPHA_ID}/runs`]: {
        status: 201,
        body: { id: RUN_ID, session_id: SESSION_ALPHA_ID, status: "queued" },
      },
      [`GET ${BASE}/runs/${RUN_ID}/events?from_seq=0`]: {
        headers: { "content-type": "text/event-stream" },
        body: RUN_STARTED_FRAME + RUN_COMPLETED_FRAME,
      },
    }),
  });

  app.onPick(() => [
    {
      name: "report.pdf",
      type: "application/pdf",
      data: new Uint8Array([1, 2, 3]),
    },
  ]);
  await app.press("id:composer-tools-toggle");
  await app.press("id:attach-file");
  await app.waitFor("id:pending-attachment-0");
  expect(app.texts()).toContain("PDF / Office");
  await app.type("id:message-input", "extract this");
  await app.press("id:send-message");
  await app.waitUntil(() =>
    app
      .requests()
      .some(
        (request) =>
          request.method === "POST" &&
          request.url === `${BASE}/sessions/${SESSION_ALPHA_ID}/runs`,
      ),
  );
  const run = app
    .requests()
    .find((request) => request.url.endsWith("/runs"));
  const body = JSON.parse(run?.body ?? "{}");
  expect(body.attachments).toEqual([
    {
      type: "document",
      name: "report.pdf",
      mime: "application/pdf",
      data_base64: "AQID",
    },
  ]);
});

test("音频附件以 base64 发送并在网关转写", async () => {
  const app = await open("./App.tsx", {
    width: 1280,
    height: 800,
    platform: "macos",
    storage: {
      "auth.token": "test-token",
      "workspace.active_space": SPACE_ID,
    },
    network: workspace({
      [`GET ${BASE}/sessions`]: { body: [SESSION_ALPHA] },
      [`GET ${BASE}/sessions/${SESSION_ALPHA_ID}/messages?limit=200`]: { body: [] },
      [`GET ${BASE}/sessions/${SESSION_ALPHA_ID}/feedback`]: { body: [] },
      [`POST ${BASE}/sessions/${SESSION_ALPHA_ID}/runs`]: {
        status: 201,
        body: { id: RUN_ID, session_id: SESSION_ALPHA_ID, status: "queued" },
      },
      [`GET ${BASE}/runs/${RUN_ID}/events?from_seq=0`]: {
        headers: { "content-type": "text/event-stream" },
        body: RUN_STARTED_FRAME + RUN_COMPLETED_FRAME,
      },
    }),
  });

  app.onPick(() => [
    {
      name: "voice-note.mp3",
      type: "audio/mpeg",
      data: new Uint8Array([1, 2, 3]),
    },
  ]);
  await app.press("id:composer-tools-toggle");
  await app.press("id:attach-audio");
  await app.waitFor("id:pending-attachment-0");
  expect(app.texts()).toContain("音频");
  await app.type("id:message-input", "transcribe this");
  await app.press("id:send-message");
  await app.waitUntil(() =>
    app
      .requests()
      .some(
        (request) =>
          request.method === "POST" &&
          request.url === `${BASE}/sessions/${SESSION_ALPHA_ID}/runs`,
      ),
  );
  const run = app
    .requests()
    .find((request) => request.url.endsWith("/runs"));
  const body = JSON.parse(run?.body ?? "{}");
  expect(body.attachments).toEqual([
    {
      type: "audio",
      name: "voice-note.mp3",
      mime: "audio/mpeg",
      data_base64: "AQID",
    },
  ]);
});

test("视频附件以 base64 发送给网关做抽帧与音频理解", async () => {
  const app = await open("./App.tsx", {
    width: 1280,
    height: 800,
    platform: "macos",
    storage: {
      "auth.token": "test-token",
      "workspace.active_space": SPACE_ID,
    },
    network: workspace({
      [`GET ${BASE}/sessions`]: { body: [SESSION_ALPHA] },
      [`GET ${BASE}/sessions/${SESSION_ALPHA_ID}/messages?limit=200`]: { body: [] },
      [`GET ${BASE}/sessions/${SESSION_ALPHA_ID}/feedback`]: { body: [] },
      [`POST ${BASE}/sessions/${SESSION_ALPHA_ID}/runs`]: {
        status: 201,
        body: { id: RUN_ID, session_id: SESSION_ALPHA_ID, status: "queued" },
      },
      [`GET ${BASE}/runs/${RUN_ID}/events?from_seq=0`]: {
        headers: { "content-type": "text/event-stream" },
        body: RUN_STARTED_FRAME + RUN_COMPLETED_FRAME,
      },
    }),
  });

  app.onPick(() => [
    {
      name: "clip.mp4",
      type: "video/mp4",
      data: new Uint8Array([1, 2, 3, 4]),
    },
  ]);
  await app.press("id:composer-tools-toggle");
  await app.press("id:attach-video");
  await app.waitFor("id:pending-attachment-0");
  expect(app.texts()).toContain("视频");
  await app.type("id:message-input", "describe this clip");
  await app.press("id:send-message");
  await app.waitUntil(() =>
    app
      .requests()
      .some(
        (request) =>
          request.method === "POST" &&
          request.url === `${BASE}/sessions/${SESSION_ALPHA_ID}/runs`,
      ),
  );
  const run = app
    .requests()
    .find((request) => request.url.endsWith("/runs"));
  const body = JSON.parse(run?.body ?? "{}");
  expect(body.attachments).toEqual([
    {
      type: "video",
      name: "clip.mp4",
      mime: "video/mp4",
      data_base64: "AQIDBA==",
    },
  ]);
});

test("生图按钮会明确请求 generate_image 工具", async () => {
  const app = await open("./App.tsx", {
    width: 1280,
    height: 800,
    platform: "macos",
    storage: {
      "auth.token": "test-token",
      "workspace.active_space": SPACE_ID,
    },
    network: workspace({
      [`GET ${BASE}/sessions`]: { body: [SESSION_ALPHA] },
      [`GET ${BASE}/sessions/${SESSION_ALPHA_ID}/messages?limit=200`]: { body: [] },
      [`GET ${BASE}/sessions/${SESSION_ALPHA_ID}/feedback`]: { body: [] },
      [`POST ${BASE}/sessions/${SESSION_ALPHA_ID}/runs`]: {
        status: 201,
        body: { id: RUN_ID, session_id: SESSION_ALPHA_ID, status: "queued" },
      },
      [`GET ${BASE}/runs/${RUN_ID}/events?from_seq=0`]: {
        headers: { "content-type": "text/event-stream" },
        body: RUN_STARTED_FRAME + RUN_COMPLETED_FRAME,
      },
    }),
  });

  await app.type("id:message-input", "a red fox");
  await app.press("id:composer-tools-toggle");
  await app.press("id:generate-image");
  await app.waitUntil(() =>
    app
      .requests()
      .some(
        (request) =>
          request.method === "POST" &&
          request.url === `${BASE}/sessions/${SESSION_ALPHA_ID}/runs`,
      ),
  );
  const run = app.requests().find((request) => request.url.endsWith("/runs"));
  expect(JSON.parse(run?.body ?? "{}").input.text).toContain("generate_image");
});

test("改图按钮会明确请求 edit_image 工具", async () => {
  const app = await open("./App.tsx", {
    width: 1280,
    height: 800,
    platform: "macos",
    storage: {
      "auth.token": "test-token",
      "workspace.active_space": SPACE_ID,
    },
    network: workspace({
      [`GET ${BASE}/sessions`]: { body: [SESSION_ALPHA] },
      [`GET ${BASE}/sessions/${SESSION_ALPHA_ID}/messages?limit=200`]: { body: [] },
      [`GET ${BASE}/sessions/${SESSION_ALPHA_ID}/feedback`]: { body: [] },
      [`POST ${BASE}/sessions/${SESSION_ALPHA_ID}/runs`]: {
        status: 201,
        body: { id: RUN_ID, session_id: SESSION_ALPHA_ID, status: "queued" },
      },
      [`GET ${BASE}/runs/${RUN_ID}/events?from_seq=0`]: {
        headers: { "content-type": "text/event-stream" },
        body: RUN_STARTED_FRAME + RUN_COMPLETED_FRAME,
      },
    }),
  });

  await app.type("id:message-input", "add a hat");
  await app.press("id:composer-tools-toggle");
  await app.press("id:edit-image");
  await app.waitUntil(() =>
    app
      .requests()
      .some(
        (request) =>
          request.method === "POST" &&
          request.url === `${BASE}/sessions/${SESSION_ALPHA_ID}/runs`,
      ),
  );
  const run = app.requests().find((request) => request.url.endsWith("/runs"));
  expect(JSON.parse(run?.body ?? "{}").input.text).toContain("edit_image");
});

test("视频按钮会明确请求 generate_video 工具", async () => {
  const app = await open("./App.tsx", {
    width: 1280,
    height: 800,
    platform: "macos",
    storage: {
      "auth.token": "test-token",
      "workspace.active_space": SPACE_ID,
    },
    network: workspace({
      [`GET ${BASE}/sessions`]: { body: [SESSION_ALPHA] },
      [`GET ${BASE}/sessions/${SESSION_ALPHA_ID}/messages?limit=200`]: { body: [] },
      [`GET ${BASE}/sessions/${SESSION_ALPHA_ID}/feedback`]: { body: [] },
      [`POST ${BASE}/sessions/${SESSION_ALPHA_ID}/runs`]: {
        status: 201,
        body: { id: RUN_ID, session_id: SESSION_ALPHA_ID, status: "queued" },
      },
      [`GET ${BASE}/runs/${RUN_ID}/events?from_seq=0`]: {
        headers: { "content-type": "text/event-stream" },
        body: RUN_STARTED_FRAME + RUN_COMPLETED_FRAME,
      },
    }),
  });

  await app.type("id:message-input", "a fox running in snow");
  await app.press("id:composer-tools-toggle");
  await app.press("id:generate-video");
  await app.waitUntil(() =>
    app
      .requests()
      .some(
        (request) =>
          request.method === "POST" &&
          request.url === `${BASE}/sessions/${SESSION_ALPHA_ID}/runs`,
      ),
  );
  const run = app.requests().find((request) => request.url.endsWith("/runs"));
  expect(JSON.parse(run?.body ?? "{}").input.text).toContain("generate_video");
});

test("搜索按钮以 search 模式发送并保留原始问题", async () => {
  const app = await open("./App.tsx", {
    width: 1280,
    height: 800,
    platform: "macos",
    storage: {
      "auth.token": "test-token",
      "workspace.active_space": SPACE_ID,
    },
    network: workspace({
      [`GET ${BASE}/sessions`]: { body: [SESSION_ALPHA] },
      [`GET ${BASE}/sessions/${SESSION_ALPHA_ID}/messages?limit=200`]: { body: [] },
      [`GET ${BASE}/sessions/${SESSION_ALPHA_ID}/feedback`]: { body: [] },
      [`POST ${BASE}/sessions/${SESSION_ALPHA_ID}/runs`]: {
        status: 201,
        body: { id: RUN_ID, session_id: SESSION_ALPHA_ID, status: "queued" },
      },
      [`GET ${BASE}/runs/${RUN_ID}/events?from_seq=0`]: {
        headers: { "content-type": "text/event-stream" },
        body: RUN_STARTED_FRAME + RUN_COMPLETED_FRAME,
      },
    }),
  });

  await app.type("id:message-input", "latest Rust release");
  await app.press("id:composer-tools-toggle");
  await app.press("id:search-mode");
  await app.waitUntil(() =>
    app
      .requests()
      .some(
        (request) =>
          request.method === "POST" &&
          request.url === `${BASE}/sessions/${SESSION_ALPHA_ID}/runs`,
      ),
  );
  const run = app.requests().find((request) => request.url.endsWith("/runs"));
  const body = JSON.parse(run?.body ?? "{}");
  expect(body.mode).toBe("search");
  expect(body.input.text).toBe("latest Rust release");
});

test("学习按钮以 study 模式发送并保留学习主题", async () => {
  const app = await open("./App.tsx", {
    width: 1280,
    height: 800,
    platform: "macos",
    storage: {
      "auth.token": "test-token",
      "workspace.active_space": SPACE_ID,
    },
    network: workspace({
      [`GET ${BASE}/sessions`]: { body: [SESSION_ALPHA] },
      [`GET ${BASE}/sessions/${SESSION_ALPHA_ID}/messages?limit=200`]: { body: [] },
      [`GET ${BASE}/sessions/${SESSION_ALPHA_ID}/feedback`]: { body: [] },
      [`POST ${BASE}/sessions/${SESSION_ALPHA_ID}/runs`]: {
        status: 201,
        body: { id: RUN_ID, session_id: SESSION_ALPHA_ID, status: "queued" },
      },
      [`GET ${BASE}/runs/${RUN_ID}/events?from_seq=0`]: {
        headers: { "content-type": "text/event-stream" },
        body: RUN_STARTED_FRAME + RUN_COMPLETED_FRAME,
      },
    }),
  });

  await app.type("id:message-input", "teach me recursion");
  await app.press("id:composer-tools-toggle");
  await app.press("id:study-mode");
  await app.waitUntil(() =>
    app
      .requests()
      .some(
        (request) =>
          request.method === "POST" &&
          request.url === `${BASE}/sessions/${SESSION_ALPHA_ID}/runs`,
      ),
  );
  const run = app.requests().find((request) => request.url.endsWith("/runs"));
  const body = JSON.parse(run?.body ?? "{}");
  expect(body.mode).toBe("study");
  expect(body.input.text).toBe("teach me recursion");
});

test("代码按钮以 code 模式发送并保留开发任务", async () => {
  const app = await open("./App.tsx", {
    width: 1280,
    height: 800,
    platform: "macos",
    storage: {
      "auth.token": "test-token",
      "workspace.active_space": SPACE_ID,
    },
    network: workspace({
      [`GET ${BASE}/sessions`]: { body: [SESSION_ALPHA] },
      [`GET ${BASE}/sessions/${SESSION_ALPHA_ID}/messages?limit=200`]: { body: [] },
      [`GET ${BASE}/sessions/${SESSION_ALPHA_ID}/feedback`]: { body: [] },
      [`POST ${BASE}/sessions/${SESSION_ALPHA_ID}/runs`]: {
        status: 201,
        body: { id: RUN_ID, session_id: SESSION_ALPHA_ID, status: "queued" },
      },
      [`GET ${BASE}/runs/${RUN_ID}/events?from_seq=0`]: {
        headers: { "content-type": "text/event-stream" },
        body: RUN_STARTED_FRAME + RUN_COMPLETED_FRAME,
      },
    }),
  });

  await app.type("id:message-input", "fix the failing test");
  await app.press("id:composer-tools-toggle");
  await app.press("id:code-mode");
  await app.waitUntil(() =>
    app
      .requests()
      .some(
        (request) =>
          request.method === "POST" &&
          request.url === `${BASE}/sessions/${SESSION_ALPHA_ID}/runs`,
      ),
  );
  const run = app.requests().find((request) => request.url.endsWith("/runs"));
  const body = JSON.parse(run?.body ?? "{}");
  expect(body.mode).toBe("code");
  expect(body.input.text).toBe("fix the failing test");
});

test("购物按钮以 shopping 模式发送并保留选购需求", async () => {
  const app = await open("./App.tsx", {
    width: 1280,
    height: 800,
    platform: "macos",
    storage: {
      "auth.token": "test-token",
      "workspace.active_space": SPACE_ID,
    },
    network: workspace({
      [`GET ${BASE}/sessions`]: { body: [SESSION_ALPHA] },
      [`GET ${BASE}/sessions/${SESSION_ALPHA_ID}/messages?limit=200`]: { body: [] },
      [`GET ${BASE}/sessions/${SESSION_ALPHA_ID}/feedback`]: { body: [] },
      [`POST ${BASE}/sessions/${SESSION_ALPHA_ID}/runs`]: {
        status: 201,
        body: { id: RUN_ID, session_id: SESSION_ALPHA_ID, status: "queued" },
      },
      [`GET ${BASE}/runs/${RUN_ID}/events?from_seq=0`]: {
        headers: { "content-type": "text/event-stream" },
        body: RUN_STARTED_FRAME + RUN_COMPLETED_FRAME,
      },
    }),
  });

  await app.type("id:message-input", "quiet laptop under $1200");
  await app.press("id:composer-tools-toggle");
  await app.press("id:shopping-mode");
  await app.waitUntil(() =>
    app
      .requests()
      .some(
        (request) =>
          request.method === "POST" &&
          request.url === `${BASE}/sessions/${SESSION_ALPHA_ID}/runs`,
      ),
  );
  const run = app.requests().find((request) => request.url.endsWith("/runs"));
  const body = JSON.parse(run?.body ?? "{}");
  expect(body.mode).toBe("shopping");
  expect(body.input.text).toBe("quiet laptop under $1200");
});
