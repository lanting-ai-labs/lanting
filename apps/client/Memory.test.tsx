import { expect, open, test } from "nsh/test";

import { MODELS, PROJECT_ALPHA, SESSION_ALPHA, USAGE_SUMMARY } from "./src/api-fixtures";
import type { Memory } from "./src/api";

const BASE = "https://api.lanting.example";
const MEMORY_ID = "00000000-0000-0000-0000-00000000beef";

test("记忆面板可以创建并显示长期记忆", async () => {
  const sourceMemoryId = "00000000-0000-0000-0000-00000000bef0";
  const memories: Memory[] = [
    {
      id: sourceMemoryId,
      scope: "user",
      content: "来自对话的自动记忆",
      pinned: false,
      source_session_id: SESSION_ALPHA.id,
    },
  ];
  const app = await open("./App.tsx", {
    width: 1280,
    height: 800,
    platform: "macos",
    storage: { "auth.token": "test-token" },
    network: {
      [`GET ${BASE}/sessions`]: { body: [SESSION_ALPHA] },
      [`GET ${BASE}/sessions/${SESSION_ALPHA.id}/messages?limit=200`]: { body: [] },
      [`GET ${BASE}/projects`]: { body: [PROJECT_ALPHA] },
      [`GET ${BASE}/models`]: { body: MODELS },
      [`GET ${BASE}/usage`]: { body: USAGE_SUMMARY },
      [`GET ${BASE}/memories`]: () => ({ body: memories }),
      [`POST ${BASE}/memories`]: (request) => {
        const body = JSON.parse(request.body ?? "{}") as {
          scope: "user" | "space" | "project";
          content: string;
        };
        const created: Memory = {
          id: MEMORY_ID,
          scope: body.scope,
          content: body.content,
          pinned: false,
        };
        memories.push(created);
        return { status: 201, body: created };
      },
    },
  });

  await app.press("id:settings-button");
  await app.waitFor("id:settings-tab-memories");
  await app.press("id:settings-tab-memories");
  await app.waitFor("id:memory-content-input");
  await app.type("id:memory-content-input", "回答尽量简洁");
  await app.press("id:memory-add");
  await app.waitFor(`id:memory-row-${MEMORY_ID}`);
  expect(app.texts()).toContain("回答尽量简洁");
  await app.press(`id:memory-source-${sourceMemoryId}`);
  await app.waitUntil(() =>
    app
      .requests()
      .some(
        (request) =>
          request.url ===
          `${BASE}/sessions/${SESSION_ALPHA.id}/messages?limit=200`,
      ),
  );
});
