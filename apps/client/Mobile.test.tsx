import { expect, open, test } from "nsh/test";

import {
  MODELS,
  PROJECT_ALPHA,
  SESSION_ALPHA,
  USAGE_SUMMARY,
} from "./src/api-fixtures";

const BASE = "https://api.lanting.example";

test("窄屏默认显示对话，键盘弹出时输入框停在键盘上方", async () => {
  const app = await open("./App.tsx", {
    storage: { "auth.token": "test-token" },
    keyboardHeight: 300,
    network: {
      [`GET ${BASE}/sessions`]: { body: [SESSION_ALPHA] },
      [`GET ${BASE}/projects`]: { body: [PROJECT_ALPHA] },
      [`GET ${BASE}/models`]: { body: MODELS },
      [`GET ${BASE}/usage`]: { body: USAGE_SUMMARY },
    },
  });

  // Narrow layout starts on the chat section, showing the active session's
  // title in the header and the composer at the bottom.
  await app.waitFor("id:chat-title");
  expect(app.texts()).toContain("已有会话");
  await app.type("id:message-input", "hi");

  const input = app.layout("id:message-input");
  expect(input).toBeDefined();
  // The viewport is 390×844 and the keyboard covers the bottom 300 points.
  expect(input!.y + input!.height).toBeLessThanOrEqual(844 - 300);
});
