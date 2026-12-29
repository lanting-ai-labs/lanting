import { expect, open, test } from "nsh/test";
import type { StubRequest, StubResponse } from "nsh/test";

import { MODELS, PROJECT_ALPHA, USAGE_SUMMARY } from "./src/api-fixtures";
import { RUN_COMPLETED_FRAME, RUN_ID, RUN_STARTED_FRAME } from "./src/gateway-frames";

const BASE = "https://api.lanting.example";
const SPACE_ID = "00000000-0000-0000-0000-0000000008d1";
const USER_ID = "00000000-0000-0000-0000-0000000008d2";
const FILE_ID = "00000000-0000-0000-0000-0000000008f1";
const TEMP_ID = "00000000-0000-0000-0000-0000000008a1";

type Routes = Record<
  string,
  StubResponse | ((request: StubRequest) => StubResponse | Promise<StubResponse>)
>;

const FILE = {
  id: FILE_ID,
  name: "notes.txt",
  mime: "text/plain",
  kind: "text",
  byte_size: 15,
  created_at: "2023-11-14T22:13:20Z",
};

function openLibrary(overrides: Routes = {}) {
  return open("./App.tsx", {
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
          tenant_id: "00000000-0000-0000-0000-0000000008d0",
          memberships: [
            { space_id: SPACE_ID, space_name: "General", role: "owner" },
          ],
          preferences: {},
        },
      },
      [`GET ${BASE}/sessions`]: { body: [] },
      [`GET ${BASE}/projects`]: { body: [PROJECT_ALPHA] },
      [`GET ${BASE}/models`]: { body: MODELS },
      [`GET ${BASE}/usage`]: { body: USAGE_SUMMARY },
      [`GET ${BASE}/credentials`]: { body: [] },
      [`GET ${BASE}/collections`]: { body: [] },
      [`GET ${BASE}/files?limit=200`]: { body: [] },
      ...overrides,
    },
  });
}

test("设置文件库可以上传并删除个人文件", async () => {
  let files: Array<typeof FILE> = [];
  const app = await openLibrary({
    [`GET ${BASE}/files?limit=200`]: () => ({ body: files }),
    [`POST ${BASE}/files?name=notes.txt&mime=text%2Fplain`]: () => {
      files = [FILE];
      return { status: 201, body: FILE };
    },
    [`DELETE ${BASE}/files/${FILE_ID}`]: () => {
      files = [];
      return { status: 204 };
    },
  });
  app.onPick(() => [
    {
      name: "notes.txt",
      type: "text/plain",
      data: new TextEncoder().encode("library marker"),
    },
  ]);
  app.onDialog(() => "删除");

  await app.press("id:settings-button");
  await app.waitFor("id:settings-tab-files");
  await app.press("id:settings-tab-files");
  await app.waitFor("id:file-library-upload");
  await app.press("id:file-library-upload");
  await app.waitFor(`id:file-library-row-${FILE_ID}`);
  expect(app.texts().some((text) => text.includes("notes.txt"))).toBe(true);
  expect(
    app
      .requests()
      .some(
        (request) =>
          request.method === "POST" &&
          request.url === `${BASE}/files?name=notes.txt&mime=text%2Fplain`,
      ),
  ).toBe(true);

  await app.press(`id:file-library-delete-${FILE_ID}`);
  await app.waitFor(`id:file-library-row-${FILE_ID}`, { state: "gone" });
  expect(
    app
      .requests()
      .some(
        (request) =>
          request.method === "DELETE" &&
          request.url === `${BASE}/files/${FILE_ID}`,
      ),
  ).toBe(true);
});

test("文件库支持上传视频文件", async () => {
  const videoFile = {
    id: "00000000-0000-0000-0000-0000000008f2",
    name: "clip.mp4",
    mime: "video/mp4",
    kind: "video",
    byte_size: 4,
    created_at: "2023-11-14T22:13:20Z",
  };
  let files: Array<typeof videoFile> = [];
  const app = await openLibrary({
    [`GET ${BASE}/files?limit=200`]: () => ({ body: files }),
    [`POST ${BASE}/files?name=clip.mp4&mime=video%2Fmp4`]: () => {
      files = [videoFile];
      return { status: 201, body: videoFile };
    },
  });
  app.onPick(() => [
    {
      name: "clip.mp4",
      type: "video/mp4",
      data: new Uint8Array([1, 2, 3, 4]),
    },
  ]);

  await app.press("id:settings-button");
  await app.waitFor("id:settings-tab-files");
  await app.press("id:settings-tab-files");
  await app.waitFor("id:file-library-upload");
  await app.press("id:file-library-upload");
  await app.waitFor(`id:file-library-row-${videoFile.id}`);
  expect(app.texts().some((text) => text.includes("视频"))).toBe(true);
  expect(
    app
      .requests()
      .some(
        (request) =>
          request.method === "POST" &&
          request.url === `${BASE}/files?name=clip.mp4&mime=video%2Fmp4`,
      ),
  ).toBe(true);
});

test("可以从文件库选择文件并随消息发送 file_id", async () => {
  const app = await openLibrary({
    [`GET ${BASE}/files?limit=200`]: { body: [FILE] },
    [`POST ${BASE}/sessions`]: {
      status: 201,
      body: {
        id: TEMP_ID,
        title: "",
        pinned: false,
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
  });

  await app.press("id:new-temporary-session");
  await app.waitFor(`id:session-title-${TEMP_ID}`);
  await app.type("id:message-input", "@文件");
  await app.waitFor(`id:composer-context-option-file-${FILE_ID}`);
  await app.press(`id:composer-context-option-file-${FILE_ID}`);
  await app.waitFor("id:pending-attachment-0");
  expect(app.value("id:message-input")).toBe("");
  await app.type("id:message-input", "summarize this file");
  await app.press("id:send-message");
  await app.waitUntil(() =>
    app
      .requests()
      .some(
        (request) =>
          request.method === "POST" &&
          request.url === `${BASE}/sessions/${TEMP_ID}/runs`,
      ),
  );
  const createRun = app
    .requests()
    .find(
      (request) =>
        request.method === "POST" &&
        request.url === `${BASE}/sessions/${TEMP_ID}/runs`,
    );
  const body = JSON.parse(createRun?.body ?? "{}");
  expect(body.attachments).toEqual([{ type: "file", file_id: FILE_ID }]);
});
