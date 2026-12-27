import { expect, open, test } from "nsh/test";
import type { StubRequest } from "nsh/test";

import {
  MODELS,
  PROJECT_ALPHA,
  SESSION_ALPHA,
  SESSION_ALPHA_ID,
  USAGE_SUMMARY,
} from "./src/api-fixtures";
import type { PromptTemplate } from "./src/api";

const BASE = "https://api.lanting.example";
const SPACE_ID = "00000000-0000-0000-0000-0000000007f1";
const USER_ID = "00000000-0000-0000-0000-0000000007f2";
const PROMPT_ID = "00000000-0000-0000-0000-0000000009c1";
const NEW_PROMPT_ID = "00000000-0000-0000-0000-0000000009c2";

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
    [`GET ${BASE}/sessions`]: { body: [SESSION_ALPHA] },
    [`GET ${BASE}/sessions/${SESSION_ALPHA_ID}/messages?limit=200`]: { body: [] },
    [`GET ${BASE}/sessions/${SESSION_ALPHA_ID}/feedback`]: { body: [] },
    [`GET ${BASE}/projects`]: { body: [PROJECT_ALPHA] },
    [`GET ${BASE}/models`]: { body: MODELS },
    [`GET ${BASE}/usage`]: { body: USAGE_SUMMARY },
    ...overrides,
  };
}

test("提示词库可以保存当前输入、复用并删除提示词", async () => {
  const prompts: PromptTemplate[] = [
    { id: PROMPT_ID, title: "总结", body: "请总结以下内容" },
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
      [`GET ${BASE}/prompts`]: () => ({ body: prompts }),
      [`POST ${BASE}/prompts`]: (request: StubRequest) => {
        const body = JSON.parse(request.body ?? "{}") as { title?: string; body?: string };
        const created: PromptTemplate = {
          id: NEW_PROMPT_ID,
          title: body.title ?? "",
          body: body.body ?? "",
        };
        prompts.push(created);
        return { status: 201, body: created };
      },
      [`DELETE ${BASE}/prompts/${NEW_PROMPT_ID}`]: () => {
        const index = prompts.findIndex((prompt) => prompt.id === NEW_PROMPT_ID);
        if (index >= 0) prompts.splice(index, 1);
        return { status: 204, body: null };
      },
    }),
  });

  await app.waitFor("id:prompt-library");
  await app.press("id:prompt-library");
  await app.waitFor("id:prompt-dialog");
  await app.waitFor(`id:prompt-use-${PROMPT_ID}`);
  await app.press(`id:prompt-use-${PROMPT_ID}`);
  await app.waitUntil(() => app.value("id:message-input") === "请总结以下内容");
  expect(app.value("id:message-input")).toBe("请总结以下内容");

  await app.press("id:prompt-library");
  await app.waitFor("id:prompt-title-input");
  await app.type("id:prompt-title-input", "翻译");
  await app.press("id:prompt-save");
  await app.waitFor(`id:prompt-row-${NEW_PROMPT_ID}`);
  const post = app
    .requests()
    .find((request) => request.method === "POST" && request.url === `${BASE}/prompts`);
  expect(JSON.parse(post?.body ?? "{}")).toEqual({
    title: "翻译",
    body: "请总结以下内容",
  });

  await app.press(`id:prompt-delete-${NEW_PROMPT_ID}`);
  await app.waitUntil(() => !app.shows(`id:prompt-row-${NEW_PROMPT_ID}`));
  expect(
    app
      .requests()
      .some(
        (request) =>
          request.method === "DELETE" && request.url === `${BASE}/prompts/${NEW_PROMPT_ID}`,
      ),
  ).toBe(true);
});
