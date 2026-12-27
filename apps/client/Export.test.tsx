import { expect, open, test } from "nsh/test";

import {
  MODELS,
  PROJECT_ALPHA,
  SESSION_ALPHA,
  SESSION_ALPHA_ID,
  USAGE_SUMMARY,
} from "./src/api-fixtures";

const BASE = "https://api.lanting.example";
const SPACE_ID = "00000000-0000-0000-0000-0000000004d1";
const USER_ID = "00000000-0000-0000-0000-0000000004d2";

test("会话可以导出 Markdown 和 JSON 并复制", async () => {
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
          tenant_id: "00000000-0000-0000-0000-0000000004d0",
          memberships: [{ space_id: SPACE_ID, space_name: "General", role: "owner" }],
          preferences: {},
        },
      },
      [`GET ${BASE}/sessions`]: { body: [SESSION_ALPHA] },
      [`GET ${BASE}/sessions/${SESSION_ALPHA_ID}/messages?limit=200`]: { body: [] },
      [`GET ${BASE}/projects`]: { body: [PROJECT_ALPHA] },
      [`GET ${BASE}/models`]: { body: MODELS },
      [`GET ${BASE}/usage`]: { body: USAGE_SUMMARY },
      [`GET ${BASE}/sessions/${SESSION_ALPHA_ID}/export?format=markdown`]: {
        body: "# 会话导出\n\nmarkdown-export-marker",
      },
      [`GET ${BASE}/sessions/${SESSION_ALPHA_ID}/export?format=json`]: {
        body: '{"marker":"json-export-marker"}',
      },
    },
  });

  await app.waitFor("id:export-session");
  await app.press("id:export-session");
  await app.waitFor("id:export-dialog");
  await app.waitFor("text:/markdown-export-marker/");

  await app.press("id:export-copy");
  await app.waitFor("text:已复制");
  expect(app.clipboardItem()?.text).toContain("markdown-export-marker");

  await app.press("id:export-format-json");
  await app.waitUntil(() =>
    app
      .requests()
      .some(
        (request) =>
          request.url === `${BASE}/sessions/${SESSION_ALPHA_ID}/export?format=json`,
      ),
  );
  await app.waitFor("text:/json-export-marker/");

  await app.press("id:export-close");
  await app.waitFor("id:export-dialog", { state: "gone" });
});
