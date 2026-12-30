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
import type { Artifact } from "./src/api";

const BASE = "https://api.lanting.example";
const SPACE_ID = "00000000-0000-0000-0000-000000000ad1";
const USER_ID = "00000000-0000-0000-0000-000000000ad2";
const ARTIFACT_ID = "00000000-0000-0000-0000-000000000ab1";

const ARTIFACT: Artifact = {
  id: ARTIFACT_ID,
  session_id: SESSION_BETA_ID,
  title: "Space page",
  kind: "document",
  language: "markdown",
  content: "# Space page\n\nShared notes",
  version: 2,
  created_at: "2023-11-14T22:13:20Z",
  updated_at: "2023-11-14T22:14:20Z",
};

test("内容中心聚合跨会话页面、媒体与文件，并可打开任意页面", async () => {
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
          tenant_id: "00000000-0000-0000-0000-000000000ad0",
          memberships: [{ space_id: SPACE_ID, space_name: "General", role: "owner" }],
          preferences: {},
        },
      },
      [`GET ${BASE}/sessions`]: { body: [SESSION_ALPHA, SESSION_BETA] },
      [`GET ${BASE}/sessions/${SESSION_ALPHA_ID}/messages?limit=200`]: { body: [] },
      [`GET ${BASE}/sessions/${SESSION_ALPHA_ID}/feedback`]: { body: [] },
      [`GET ${BASE}/sessions/${SESSION_BETA_ID}/messages?limit=200`]: { body: [] },
      [`GET ${BASE}/sessions/${SESSION_BETA_ID}/feedback`]: { body: [] },
      [`GET ${BASE}/sessions/${SESSION_BETA_ID}/artifacts`]: { body: [ARTIFACT] },
      [`GET ${BASE}/artifacts?limit=100`]: { body: [ARTIFACT] },
      [`GET ${BASE}/media?limit=100`]: { body: [] },
      [`GET ${BASE}/files?limit=200`]: { body: [] },
      [`GET ${BASE}/projects`]: { body: [PROJECT_ALPHA] },
      [`GET ${BASE}/models`]: { body: MODELS },
      [`GET ${BASE}/usage`]: { body: USAGE_SUMMARY },
    },
  });

  expect(app.texts()).toContain("内容中心");
  await app.press("id:open-space");
  await app.waitFor("id:space-dialog");
  expect(app.texts()).toContain("空间内容中心");
  await app.waitFor(`id:space-page-${ARTIFACT_ID}`);
  expect(app.texts()).toContain("Space page");

  await app.press("id:space-tab-files");
  await app.waitFor("id:file-library-upload");
  await app.press("id:space-tab-media");
  await app.waitFor("id:media-refresh");
  await app.press("id:space-tab-pages");
  await app.waitFor(`id:space-open-page-${ARTIFACT_ID}`);

  await app.press(`id:space-open-page-${ARTIFACT_ID}`);
  await app.waitFor("id:canvas-dialog");
  expect(app.value("id:artifact-title-input")).toBe("Space page");
});
