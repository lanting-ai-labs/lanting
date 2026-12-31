import { expect, open, test } from "nsh/test";

import {
  MODELS,
  PROJECT_ALPHA,
  SESSION_ALPHA,
  SESSION_ALPHA_ID,
  USAGE_SUMMARY,
} from "./src/api-fixtures";
import type { Message, SessionTurnPage } from "./src/api";

const BASE = "https://api.lanting.example";
const SPACE_ID = "00000000-0000-0000-0000-0000000000f1";
const USER_ID = "00000000-0000-0000-0000-0000000000f2";

function message(
  id: string,
  role: Message["role"],
  text: string,
): Message {
  return {
    id,
    session_id: SESSION_ALPHA_ID,
    role,
    parts: [{ type: "text", text }],
    created_at: "2026-01-01T00:00:00Z",
  };
}

test("悬停顶部显示轮次与会话结束入口，离开后隐藏", async () => {
  const messages = [
    message("u-1", "user", "第一轮的问题"),
    message("a-1", "assistant", "第一轮的回答"),
    message("u-2", "user", "第二轮的问题"),
    message("a-2", "assistant", "第二轮的回答"),
  ];
  const turns: SessionTurnPage = {
    total: 2,
    turns: [
      {
        number: 1,
        message_id: "u-1",
        preview: "第一轮的问题",
        created_at: "2026-01-01T00:00:00Z",
      },
      {
        number: 2,
        message_id: "u-2",
        preview: "第二轮的问题",
        created_at: "2026-01-01T00:01:00Z",
      },
    ],
  };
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
          tenant_id: "00000000-0000-0000-0000-0000000000f0",
          memberships: [
            {
              space_id: SPACE_ID,
              space_name: "General",
              role: "owner",
            },
          ],
        },
      },
      [`GET ${BASE}/sessions`]: { body: [SESSION_ALPHA] },
      [`GET ${BASE}/sessions/${SESSION_ALPHA_ID}/messages?limit=200`]: {
        body: messages,
      },
      [`GET ${BASE}/sessions/${SESSION_ALPHA_ID}/turns?limit=100`]: {
        body: turns,
      },
      [`GET ${BASE}/projects`]: { body: [PROJECT_ALPHA] },
      [`GET ${BASE}/models`]: { body: MODELS },
      [`GET ${BASE}/usage`]: { body: USAGE_SUMMARY },
    },
  });

  await app.waitFor("id:top-navigation-zone");
  await app.waitFor("id:turn-navigator", { state: "gone" });
  await app.hover("id:top-navigation-zone");
  await app.waitFor("id:turn-navigator");
  await app.waitFor("id:jump-session-end");
  await app.waitUntil(() => app.texts().includes("第 1 / 2 轮"));
  await app.press("id:turn-navigator");
  await app.waitFor("id:turn-option-2");
  await app.press("id:turn-option-2");
  await app.waitUntil(() => app.texts().includes("第 2 / 2 轮"));
  expect(app.texts()).toContain("第二轮的问题");
  await app.press("id:previous-turn");
  await app.waitUntil(() => app.texts().includes("第 1 / 2 轮"));
  await app.press("id:jump-session-end");
  await app.waitUntil(() => app.texts().includes("第 2 / 2 轮"));
  await app.hover("id:messages");
  await app.waitFor("id:turn-navigator", { state: "gone" });
}, 60_000);

test("长思考可独立滚动并快速回到思考开头", async () => {
  const reasoning = Array.from(
    { length: 80 },
    (_, index) => `第 ${index + 1} 段推理内容：检查条件、证据与下一步。`,
  ).join("\n");
  const messageId = "assistant-reasoning";
  const rowId = `${messageId}:reasoning:0`;
  const app = await open("./App.tsx", {
    width: 1100,
    height: 720,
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
          tenant_id: "00000000-0000-0000-0000-0000000000f0",
          memberships: [
            {
              space_id: SPACE_ID,
              space_name: "General",
              role: "owner",
            },
          ],
        },
      },
      [`GET ${BASE}/sessions`]: { body: [SESSION_ALPHA] },
      [`GET ${BASE}/sessions/${SESSION_ALPHA_ID}/messages?limit=200`]: {
        body: [
          {
            id: messageId,
            session_id: SESSION_ALPHA_ID,
            role: "assistant",
            parts: [{ type: "reasoning", text: reasoning }],
            created_at: "2026-01-01T00:00:00Z",
          },
        ],
      },
      [`GET ${BASE}/sessions/${SESSION_ALPHA_ID}/turns?limit=100`]: {
        body: { total: 0, turns: [] },
      },
      [`GET ${BASE}/projects`]: { body: [PROJECT_ALPHA] },
      [`GET ${BASE}/models`]: { body: MODELS },
      [`GET ${BASE}/usage`]: { body: USAGE_SUMMARY },
    },
  });

  await app.press(`id:tool-toggle-${rowId}`);
  await app.waitFor(`id:reasoning-scroll-${rowId}`);
  await app.scroll(`id:reasoning-scroll-${rowId}`, 500);
  await app.waitFor(`id:reasoning-return-${rowId}`);
  await app.press(`id:reasoning-return-${rowId}`);
  await app.waitFor(`id:reasoning-return-${rowId}`, { state: "gone" });
}, 60_000);

test("会话起始会补齐全部更早历史后再定位", async () => {
  const initial = Array.from({ length: 200 }, (_, index) =>
    message(
      `m-${index}`,
      index % 2 === 0 ? "user" : "assistant",
      `消息 ${index}`,
    ),
  );
  const older = [
    message("old-user", "user", "会话最早的问题"),
    message("old-assistant", "assistant", "会话最早的回答"),
  ];
  const app = await open("./App.tsx", {
    width: 1200,
    height: 760,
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
          tenant_id: "00000000-0000-0000-0000-0000000000f0",
          memberships: [
            {
              space_id: SPACE_ID,
              space_name: "General",
              role: "owner",
            },
          ],
        },
      },
      [`GET ${BASE}/sessions`]: { body: [SESSION_ALPHA] },
      [`GET ${BASE}/sessions/${SESSION_ALPHA_ID}/messages?limit=200`]: {
        body: initial,
      },
      [`GET ${BASE}/sessions/${SESSION_ALPHA_ID}/messages?limit=200&before=m-0`]:
        { body: older },
      [`GET ${BASE}/sessions/${SESSION_ALPHA_ID}/turns?limit=100`]: {
        body: {
          total: 101,
          turns: [
            {
              number: 101,
              message_id: "m-198",
              preview: "消息 198",
              created_at: "2026-01-01T00:01:00Z",
            },
          ],
        },
      },
      [`GET ${BASE}/projects`]: { body: [PROJECT_ALPHA] },
      [`GET ${BASE}/models`]: { body: MODELS },
      [`GET ${BASE}/usage`]: { body: USAGE_SUMMARY },
    },
  });

  await app.waitFor("id:bottom-navigation-zone");
  await app.waitFor("id:jump-session-start", { state: "gone" });
  await app.hover("id:bottom-navigation-zone");
  await app.waitFor("id:jump-session-start");
  await app.press("id:jump-session-start");
  await app.waitUntil(() =>
    app
      .requests()
      .some(
        (request) =>
          request.url ===
          `${BASE}/sessions/${SESSION_ALPHA_ID}/messages?limit=200&before=m-0`,
      ),
  );
  await app.hover("id:top-navigation-zone");
  await app.waitFor("id:turn-navigator");
  await app.waitUntil(() => app.texts().includes("第 1 / 101 轮"));
  expect(app.texts()).toContain("会话最早的问题");
}, 60_000);
