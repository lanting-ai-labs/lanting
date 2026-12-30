import { expect, open, test } from "nsh/test";

import {
  MODELS,
  PROJECT_ALPHA,
  SESSION_ALPHA,
  USAGE_SUMMARY,
} from "./src/api-fixtures";
import type { Message, Session } from "./src/api";

const BASE = "https://api.lanting.example";
const SPACE_ID = "00000000-0000-0000-0000-0000000003d1";
const USER_ID = "00000000-0000-0000-0000-0000000003d2";

function session(index: number): Session {
  return {
    ...SESSION_ALPHA,
    id: `00000000-0000-0000-0000-${String(index + 1).padStart(12, "0")}`,
    title: `会话 ${index + 1}`,
  };
}

function message(index: number, sessionId: string): Message {
  return {
    id: `00000000-0000-0000-0000-${String(index + 0x900).padStart(12, "0")}`,
    session_id: sessionId,
    role: index % 2 === 0 ? "assistant" : "user",
    parts: [{ type: "text", text: `message ${index}` }],
  };
}

test("会话列表满一页后可以加载下一页", async () => {
  const firstPage = Array.from({ length: 50 }, (_, index) => session(index));
  const extra = {
    ...SESSION_ALPHA,
    id: "00000000-0000-0000-0000-0000000003ff",
    title: "第二页会话",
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
          tenant_id: "00000000-0000-0000-0000-0000000003d0",
          memberships: [{ space_id: SPACE_ID, space_name: "General", role: "owner" }],
          preferences: {},
        },
      },
      [`GET ${BASE}/sessions`]: { body: firstPage },
      [`GET ${BASE}/sessions?limit=50&offset=50`]: { body: [extra] },
      [`GET ${BASE}/sessions/${firstPage[0].id}/messages?limit=200`]: { body: [] },
      [`GET ${BASE}/projects`]: { body: [PROJECT_ALPHA] },
      [`GET ${BASE}/models`]: { body: MODELS },
      [`GET ${BASE}/usage`]: { body: USAGE_SUMMARY },
    },
  });

  await app.waitFor("id:load-more-sessions");
  await app.press("id:load-more-sessions");
  await app.waitUntil(() =>
    app
      .requests()
      .some((request) => request.url === `${BASE}/sessions?limit=50&offset=50`),
  );
  await app.scroll("id:session-list", 5000);
  await app.waitFor("text:第二页会话");
  expect(app.shows("id:load-more-sessions")).toBe(false);
});

test("长会话可以按游标加载更早消息", async () => {
  const sessionId = SESSION_ALPHA.id;
  const older = Array.from({ length: 5 }, (_, index) => message(index, sessionId));
  const latest = Array.from({ length: 200 }, (_, index) =>
    message(index + 5, sessionId),
  );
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
          tenant_id: "00000000-0000-0000-0000-0000000003d0",
          memberships: [{ space_id: SPACE_ID, space_name: "General", role: "owner" }],
          preferences: {},
        },
      },
      [`GET ${BASE}/sessions`]: { body: [SESSION_ALPHA] },
      [`GET ${BASE}/sessions/${sessionId}/messages?limit=200`]: {
        body: latest,
      },
      [`GET ${BASE}/sessions/${sessionId}/messages?limit=200&before=${latest[0].id}`]: {
        body: older,
      },
      [`GET ${BASE}/sessions/${sessionId}/feedback`]: { body: [] },
      [`GET ${BASE}/projects`]: { body: [PROJECT_ALPHA] },
      [`GET ${BASE}/models`]: { body: MODELS },
      [`GET ${BASE}/usage`]: { body: USAGE_SUMMARY },
    },
  });

  await app.waitFor("id:load-older-messages");
  await app.press("id:load-older-messages");
  await app.waitUntil(() =>
    app
      .requests()
      .some(
        (request) =>
          request.url ===
          `${BASE}/sessions/${sessionId}/messages?limit=200&before=${latest[0].id}`,
      ),
  );
  await app.waitFor("id:load-older-messages", { state: "gone" });
  await app.scroll("id:messages", -50000);
  await app.waitFor("text:message 0");
  expect(app.texts()).toContain("message 0");
}, 60_000);
