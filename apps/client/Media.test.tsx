import { expect, open, test } from "nsh/test";

import {
  MODELS,
  PROJECT_ALPHA,
  SESSION_ALPHA,
  SESSION_ALPHA_ID,
  USAGE_SUMMARY,
} from "./src/api-fixtures";

const BASE = "https://api.lanting.example";
const SPACE_ID = "00000000-0000-0000-0000-0000000007f1";
const USER_ID = "00000000-0000-0000-0000-0000000007f2";
const MEDIA_ID = "00000000-0000-0000-0000-0000000009b1";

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

test("媒体库列出生成的媒体并可打开与复制链接", async () => {
  const app = await open("./App.tsx", {
    width: 1280,
    height: 800,
    platform: "macos",
    storage: {
      "auth.token": "test-token",
      "workspace.active_space": SPACE_ID,
    },
    network: workspace({
      [`GET ${BASE}/media?limit=100`]: {
        body: [
          {
            id: MEDIA_ID,
            kind: "image",
            mime: "image/png",
            byte_size: 2048,
            session_id: SESSION_ALPHA_ID,
            run_id: null,
            created_at: "2026-12-27T12:00:00Z",
            url: "/media/library-token",
          },
        ],
      },
    }),
  });

  await app.waitFor("id:settings-button");
  await app.press("id:settings-button");
  await app.waitFor("id:settings-tab-media");
  await app.press("id:settings-tab-media");
  await app.waitFor(`id:media-item-${MEDIA_ID}`);
  expect(app.texts()).toContain("图片 · image/png");
  expect(app.texts().some((text) => text.includes("2.0 KB"))).toBe(true);

  await app.press(`id:media-open-${MEDIA_ID}`);
  await app.waitUntil(() =>
    app.openedUrls().some((url) => url === `${BASE}/media/library-token`),
  );

  await app.press(`id:media-copy-${MEDIA_ID}`);
  await app.waitUntil(() =>
    Boolean(app.clipboard()?.includes(`${BASE}/media/library-token`)),
  );
});
