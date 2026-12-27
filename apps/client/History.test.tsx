import { expect, open, test } from "nsh/test";

import {
  MODELS,
  PROJECT_ALPHA,
  SESSION_ALPHA,
  SESSION_ALPHA_ID,
  SESSION_BETA,
  SESSION_BETA_ID,
  USAGE_SUMMARY,
} from "./src/api-fixtures";
import type { Message } from "./src/api";

const BASE = "https://api.lanting.example";
const SPACE_ID = "00000000-0000-0000-0000-0000000000f1";
const USER_ID = "00000000-0000-0000-0000-0000000000f2";

function message(sessionId: string, id: string, role: Message["role"], text: string): Message {
  return {
    id,
    session_id: sessionId,
    role,
    parts: [{ type: "text", text }],
  };
}

test("刷新和切换会话时恢复服务端历史消息", async () => {
  const alphaMessages = [
    message(SESSION_ALPHA_ID, "a-1", "user", "历史问题"),
    message(SESSION_ALPHA_ID, "a-2", "assistant", "历史回答"),
  ];
  const betaMessages = [
    message(SESSION_BETA_ID, "b-1", "user", "第二个会话的问题"),
    message(SESSION_BETA_ID, "b-2", "assistant", "第二个会话的回答"),
  ];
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
      [`GET ${BASE}/sessions`]: { body: [SESSION_ALPHA, SESSION_BETA] },
      [`GET ${BASE}/sessions/${SESSION_ALPHA_ID}/messages?limit=200`]: {
        body: alphaMessages,
      },
      [`GET ${BASE}/sessions/${SESSION_BETA_ID}/messages?limit=200`]: {
        body: betaMessages,
      },
      [`GET ${BASE}/projects`]: { body: [PROJECT_ALPHA] },
      [`GET ${BASE}/models`]: { body: MODELS },
      [`GET ${BASE}/usage`]: { body: USAGE_SUMMARY },
    },
  });

  await app.waitFor("text:历史问题");
  await app.waitFor("text:历史回答");
  expect(app.texts()).toContain("历史问题");
  expect(app.texts()).toContain("历史回答");

  await app.press(`id:session-title-${SESSION_BETA_ID}`);
  await app.waitFor("text:第二个会话的问题");
  await app.waitFor("text:第二个会话的回答");
  await app.waitFor("text:历史回答", { state: "gone" });
});
