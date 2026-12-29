import { expect, open, test } from "nsh/test";

import {
  MODELS,
  PROJECT_ALPHA,
  SESSION_ALPHA,
  SESSION_ALPHA_ID,
  USAGE_SUMMARY,
} from "./src/api-fixtures";
import { COMPLETED_RUN_FRAMES, RUN_ID } from "./src/gateway-frames";

const BASE = "https://api.lanting.example";
const SPACE_ID = "00000000-0000-0000-0000-0000000007f1";
const USER_ID = "00000000-0000-0000-0000-0000000007f2";

function runFrames(...deltas: string[]): string {
  let seq = 1;
  const frame = (event: string, kind: Record<string, unknown>): string => {
    const body = JSON.stringify({
      run_id: RUN_ID,
      seq,
      kind,
      created_at: "2023-11-14T22:13:20Z",
    });
    const line = `id: ${seq}\nevent: ${event}\ndata: ${body}\n\n`;
    seq += 1;
    return line;
  };
  let out = frame("run.started", { type: "run_started", model: "mock-model" });
  for (const text of deltas) {
    out += frame("message.delta", { type: "message_delta", text });
  }
  out += frame("run.completed", {
    type: "run_completed",
    message_id: "00000000-0000-0000-0000-000000000055",
  });
  return out;
}

function workspace(
  overrides: Record<string, unknown> = {},
  preferences: Record<string, unknown> = {},
) {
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
        preferences,
      },
    },
    [`GET ${BASE}/sessions`]: { body: [] },
    [`GET ${BASE}/projects`]: { body: [PROJECT_ALPHA] },
    [`GET ${BASE}/models`]: { body: MODELS },
    [`GET ${BASE}/usage`]: { body: USAGE_SUMMARY },
    ...overrides,
  };
}

test("语音模式识别说话、自动发送并朗读回复", async () => {
  const app = await open("./App.tsx", {
    width: 1280,
    height: 800,
    platform: "macos",
    storage: {
      "auth.token": "test-token",
      "workspace.active_space": SPACE_ID,
    },
    network: workspace(
      {
        [`GET ${BASE}/sessions`]: { body: [SESSION_ALPHA] },
        [`GET ${BASE}/sessions/${SESSION_ALPHA_ID}/messages?limit=200`]: { body: [] },
        [`GET ${BASE}/sessions/${SESSION_ALPHA_ID}/feedback`]: { body: [] },
        [`POST ${BASE}/sessions/${SESSION_ALPHA_ID}/runs`]: {
          status: 201,
          body: { id: RUN_ID, session_id: SESSION_ALPHA_ID, status: "queued" },
        },
        [`GET ${BASE}/runs/${RUN_ID}/events?from_seq=0`]: {
          headers: { "content-type": "text/event-stream" },
          body: COMPLETED_RUN_FRAMES,
        },
        [`POST ${BASE}/audio/speech`]: {
          body: {
            url: "/media/audio-token",
            mime: "audio/mpeg",
            model: "gpt-4o-mini-tts",
            voice: "coral",
          },
        },
      },
      { tts_voice: "coral" },
    ),
  });

  await app.press("id:voice-mode");
  await app.waitFor("id:voice-dialog");
  await app.waitFor("id:voice-start");
  await app.press("id:voice-start");
  await app.waitUntil(() => app.shows("id:voice-stop"));

  await app.fake("nsh-extra/speech", "hear", ["你好，世界"]);
  await app.waitUntil(() => app.texts().some((text) => text.includes("你好，世界")));

  await app.fake("nsh-extra/speech", "end", []);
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
  expect(JSON.parse(run?.body ?? "{}").input.text).toBe("你好，世界");

  await app.waitUntil(() =>
    app
      .requests()
      .some((request) => request.method === "POST" && request.url === `${BASE}/audio/speech`),
  );
  const speech = app
    .requests()
    .find((request) => request.method === "POST" && request.url === `${BASE}/audio/speech`);
  const body = JSON.parse(speech?.body ?? "{}");
  expect(body.input).toBe("hello");
  expect(body.session_id).toBe(SESSION_ALPHA_ID);
  expect(body.voice).toBe("coral");
  expect(
    app.audio().some(
      (call) => call.command === "open" && call.src.endsWith("/media/audio-token"),
    ),
  ).toBe(true);
});

test("输入框听写会实时追加草稿且不会自动发送", async () => {
  const app = await open("./App.tsx", {
    width: 1280,
    height: 800,
    platform: "macos",
    storage: {
      "auth.token": "test-token",
      "workspace.active_space": SPACE_ID,
    },
    network: workspace(
      {
        [`GET ${BASE}/sessions`]: { body: [SESSION_ALPHA] },
        [`GET ${BASE}/sessions/${SESSION_ALPHA_ID}/messages?limit=200`]: { body: [] },
        [`GET ${BASE}/sessions/${SESSION_ALPHA_ID}/feedback`]: { body: [] },
      },
      { speech_language: "en-US" },
    ),
  });

  await app.waitFor(`id:session-row-${SESSION_ALPHA_ID}`);
  await app.type("id:message-input", "Draft:");
  await app.press("id:composer-dictation");
  await app.waitFor("id:composer-dictation-status");

  await app.fake("nsh-extra/speech", "hear", ["hello"]);
  await app.waitUntil(() => app.value("id:message-input") === "Draft: hello");
  await app.fake("nsh-extra/speech", "hear", ["hello world"]);
  await app.waitUntil(
    () => app.value("id:message-input") === "Draft: hello world",
  );
  await app.fake("nsh-extra/speech", "end", []);
  await app.waitUntil(() => !app.shows("id:composer-dictation-status"));
  expect(app.value("id:message-input")).toBe("Draft: hello world");
  expect(
    app
      .requests()
      .some((request) => request.url === `${BASE}/sessions/${SESSION_ALPHA_ID}/runs`),
  ).toBe(false);
});

test("听写中手动编辑会收尾，取消会恢复原有草稿", async () => {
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
    }),
  });

  await app.waitFor(`id:session-row-${SESSION_ALPHA_ID}`);
  await app.type("id:message-input", "Base");
  await app.press("id:composer-dictation");
  await app.fake("nsh-extra/speech", "hear", ["spoken"]);
  await app.waitUntil(() => app.value("id:message-input") === "Base spoken");

  await app.clear("id:message-input");
  await app.type("id:message-input", "Edited manually");
  await app.waitUntil(() => !app.shows("id:composer-dictation-status"));
  expect(app.value("id:message-input")).toBe("Edited manually");

  await app.press("id:composer-dictation");
  await app.fake("nsh-extra/speech", "hear", ["discard me"]);
  await app.waitUntil(
    () => app.value("id:message-input") === "Edited manually discard me",
  );
  await app.press("id:composer-dictation-cancel");
  await app.waitUntil(() => !app.shows("id:composer-dictation-status"));
  expect(app.value("id:message-input")).toBe("Edited manually");
});

test("助手消息的朗读按钮会调用语音合成", async () => {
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
            id: "00000000-0000-0000-0000-0000000008a1",
            session_id: SESSION_ALPHA_ID,
            role: "assistant",
            parts: [{ type: "text", text: "这是回答内容" }],
          },
        ],
      },
      [`GET ${BASE}/sessions/${SESSION_ALPHA_ID}/feedback`]: { body: [] },
      [`POST ${BASE}/audio/speech`]: {
        body: {
          url: "/media/audio-token",
          mime: "audio/mpeg",
          model: "gpt-4o-mini-tts",
          voice: "alloy",
        },
      },
    }),
  });

  await app.waitFor("id:speak-message-00000000-0000-0000-0000-0000000008a1");
  await app.press("id:speak-message-00000000-0000-0000-0000-0000000008a1");
  await app.waitUntil(() =>
    app
      .requests()
      .some((request) => request.method === "POST" && request.url === `${BASE}/audio/speech`),
  );
  const speech = app
    .requests()
    .find((request) => request.method === "POST" && request.url === `${BASE}/audio/speech`);
  expect(JSON.parse(speech?.body ?? "{}").input).toBe("这是回答内容");
});

test("流式回复会分句排队朗读", async () => {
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
        body: runFrames("第一句。", "第二句。"),
      },
      [`POST ${BASE}/audio/speech`]: {
        body: {
          url: "/media/audio-token",
          mime: "audio/mpeg",
          model: "gpt-4o-mini-tts",
          voice: "alloy",
        },
      },
    }),
  });

  await app.press("id:voice-mode");
  await app.waitFor("id:voice-dialog");
  await app.press("id:voice-start");
  await app.fake("nsh-extra/speech", "hear", ["请回答"]);
  await app.fake("nsh-extra/speech", "end", []);
  await app.waitUntil(() => {
    const speech = app
      .requests()
      .filter((request) => request.method === "POST" && request.url === `${BASE}/audio/speech`);
    return speech.length >= 1 && JSON.parse(speech[0].body ?? "{}").input === "第一句。";
  });
  await app.endAudio();
  await app.waitUntil(() => {
    const speech = app
      .requests()
      .filter((request) => request.method === "POST" && request.url === `${BASE}/audio/speech`);
    return speech.length >= 2 && JSON.parse(speech[1].body ?? "{}").input === "第二句。";
  });
});

test("连续语音对话在朗读时保持监听并可开口打断", async () => {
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
        body: COMPLETED_RUN_FRAMES,
      },
      [`POST ${BASE}/audio/speech`]: {
        body: {
          url: "/media/audio-token",
          mime: "audio/mpeg",
          model: "gpt-4o-mini-tts",
          voice: "alloy",
        },
      },
    }),
  });

  await app.press("id:voice-mode");
  await app.waitFor("id:voice-dialog");
  await app.press("id:voice-continuous");
  await app.waitUntil(() => app.shows("id:voice-stop"));

  await app.fake("nsh-extra/speech", "hear", ["你好"]);
  await app.fake("nsh-extra/speech", "end", []);
  await app.waitUntil(() =>
    app
      .requests()
      .some((request) => request.method === "POST" && request.url === `${BASE}/audio/speech`),
  );
  await app.waitUntil(() =>
    app.audio().some((call) => call.command === "open" && call.src.endsWith("/media/audio-token")),
  );

  await app.fake("nsh-extra/speech", "hear", ["等一下"]);
  await app.waitUntil(() =>
    app.audio().some((call) => call.command === "pause" || call.command === "close"),
  );
  await app.fake("nsh-extra/speech", "end", []);
  await app.waitUntil(
    () =>
      app
        .requests()
        .filter(
          (request) =>
            request.method === "POST" &&
            request.url === `${BASE}/sessions/${SESSION_ALPHA_ID}/runs`,
        ).length >= 2,
  );
  const runs = app
    .requests()
    .filter(
      (request) =>
        request.method === "POST" &&
        request.url === `${BASE}/sessions/${SESSION_ALPHA_ID}/runs`,
    );
  expect(JSON.parse(runs[1].body ?? "{}").input.text).toBe("等一下");
});
