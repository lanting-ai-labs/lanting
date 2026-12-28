import { expect, open, test } from "nsh/test";

import {
  MODELS,
  PROJECT_ALPHA,
  SESSION_ALPHA,
  SESSION_ALPHA_ID,
  USAGE_SUMMARY,
} from "./src/api-fixtures";

const BASE = "https://api.lanting.example";
const SPACE_ID = "00000000-0000-0000-0000-0000000009f1";
const USER_ID = "00000000-0000-0000-0000-0000000009f2";
const USER_MESSAGE_ID = "00000000-0000-0000-0000-0000000009b1";
const ASSISTANT_MESSAGE_ID = "00000000-0000-0000-0000-0000000009b2";
const SUGGESTION = "Give me a concrete example";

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
        tenant_id: "00000000-0000-0000-0000-0000000009f0",
        memberships: [{ space_id: SPACE_ID, space_name: "General", role: "owner" }],
        preferences: {},
      },
    },
    [`GET ${BASE}/sessions`]: { body: [SESSION_ALPHA] },
    [`GET ${BASE}/sessions/${SESSION_ALPHA_ID}/messages?limit=200`]: {
      body: [
        {
          id: USER_MESSAGE_ID,
          session_id: SESSION_ALPHA_ID,
          role: "user",
          parts: [{ type: "text", text: "Explain this feature" }],
        },
        {
          id: ASSISTANT_MESSAGE_ID,
          session_id: SESSION_ALPHA_ID,
          role: "assistant",
          parts: [{ type: "text", text: "It suggests your likely next message." }],
        },
      ],
    },
    [`GET ${BASE}/sessions/${SESSION_ALPHA_ID}/feedback`]: { body: [] },
    [`GET ${BASE}/projects`]: { body: [PROJECT_ALPHA] },
    [`GET ${BASE}/models`]: { body: MODELS },
    [`GET ${BASE}/usage`]: { body: USAGE_SUMMARY },
    ...overrides,
  };
}

test("回复后显示预测建议并可用 Tab 填入输入框", async () => {
  const predictionRequests: unknown[] = [];
  const app = await open("./App.tsx", {
    width: 1280,
    height: 800,
    platform: "web",
    storage: {
      "auth.token": "test-token",
      "workspace.active_space": SPACE_ID,
      "ui.model": "openai:gpt-4o",
    },
    network: workspace({
      [`POST ${BASE}/sessions/${SESSION_ALPHA_ID}/prediction`]: (
        request: { body?: string | null },
      ) => {
        predictionRequests.push(JSON.parse(request.body ?? "{}"));
        return {
          body: { suggestion: SUGGESTION, model: "openai:gpt-4o" },
        };
      },
    }),
  });

  await app.waitFor("id:composer-prediction");
  expect(app.texts()).toContain(SUGGESTION);
  expect(predictionRequests).toEqual([{ model: "openai:gpt-4o" }]);

  await app.keyboard.press("tab");
  await app.waitUntil(() => app.value("id:message-input") === SUGGESTION);
  await app.waitFor("id:composer-prediction", { state: "gone" });
});

test("手机端可以点击预测建议填入输入框", async () => {
  const app = await open("./App.tsx", {
    width: 390,
    height: 844,
    platform: "ios",
    storage: {
      "auth.token": "test-token",
      "workspace.active_space": SPACE_ID,
    },
    network: workspace({
      [`POST ${BASE}/sessions/${SESSION_ALPHA_ID}/prediction`]: {
        body: { suggestion: SUGGESTION, model: "mock-model" },
      },
    }),
  });

  await app.waitFor("id:composer-prediction");
  await app.press("id:accept-prediction");
  expect(app.value("id:message-input")).toBe(SUGGESTION);
  await app.waitFor("id:composer-prediction", { state: "gone" });
});

test("手机端硬件键盘可以用空格接受预测", async () => {
  const app = await open("./App.tsx", {
    width: 390,
    height: 844,
    platform: "ios",
    storage: {
      "auth.token": "test-token",
      "workspace.active_space": SPACE_ID,
    },
    network: workspace({
      [`POST ${BASE}/sessions/${SESSION_ALPHA_ID}/prediction`]: {
        body: { suggestion: SUGGESTION, model: "mock-model" },
      },
    }),
  });

  await app.waitFor("id:composer-prediction");
  await app.keyboard.press("space");
  await app.waitUntil(() => app.value("id:message-input") === SUGGESTION);
  await app.waitFor("id:composer-prediction", { state: "gone" });
});
