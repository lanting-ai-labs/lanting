import { expect, open, test } from "nsh/test";
import type { StubRequest, StubResponse } from "nsh/test";

import {
  MODELS,
  PROJECT_ALPHA,
  SESSION_ALPHA,
  SESSION_BETA,
  USAGE_SUMMARY,
} from "./src/api-fixtures";

const BASE = "https://api.lanting.example";
const SPACE_ID = "00000000-0000-0000-0000-0000000009f1";
const USER_ID = "00000000-0000-0000-0000-0000000009f2";
const ARTIFACT_ID = "00000000-0000-0000-0000-0000000009a1";
const FILE_ID = "00000000-0000-0000-0000-0000000009a2";
const DOCUMENT_ID = "00000000-0000-0000-0000-0000000009a3";
const CHUNK_ID = "00000000-0000-0000-0000-0000000009a4";

type Routes = Record<
  string,
  StubResponse | ((request: StubRequest) => StubResponse | Promise<StubResponse>)
>;

const file = {
  id: FILE_ID,
  name: "release.pdf",
  mime: "application/pdf",
  kind: "document",
  byte_size: 2048,
  created_at: "2026-01-01T09:00:00Z",
};

function workspace(overrides: Routes = {}): Routes {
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
    [`GET ${BASE}/sessions`]: { body: [SESSION_ALPHA, SESSION_BETA] },
    [`GET ${BASE}/sessions/${SESSION_ALPHA.id}/messages?limit=200`]: { body: [] },
    [`GET ${BASE}/sessions/${SESSION_BETA.id}/messages?limit=200`]: { body: [] },
    [`GET ${BASE}/projects`]: { body: [PROJECT_ALPHA] },
    [`GET ${BASE}/models`]: { body: MODELS },
    [`GET ${BASE}/usage`]: { body: USAGE_SUMMARY },
    [`GET ${BASE}/notifications?limit=50`]: { body: [] },
    [`GET ${BASE}/files?limit=200`]: { body: [file] },
    ...overrides,
  };
}

const searchResult = {
  query: "release",
  sessions: [SESSION_BETA],
  projects: [PROJECT_ALPHA],
  artifacts: [
    {
      id: ARTIFACT_ID,
      session_id: SESSION_ALPHA.id,
      title: "Release plan",
      kind: "document",
      language: "markdown",
      content: "release checklist",
      version: 1,
      created_at: "2026-01-01T09:00:00Z",
      updated_at: "2026-01-01T09:00:00Z",
    },
  ],
  files: [file],
  documents: [
    {
      id: DOCUMENT_ID,
      collection_id: null,
      name: "Release guide",
      mime: "text/plain",
      byte_size: 120,
      status: "ready",
      created_at: "2026-01-01T09:00:00Z",
    },
  ],
  knowledge: [
    {
      chunk_id: CHUNK_ID,
      document_id: DOCUMENT_ID,
      document_name: "Release guide",
      content: "release checklist snippet",
      page: 1,
      char_offset: 0,
      score: 0.9,
    },
  ],
};

test("全局搜索聚合会话、项目、页面、文件与知识库并可打开结果", async () => {
  const app = await open("./App.tsx", {
    width: 1280,
    height: 800,
    platform: "macos",
    storage: {
      "auth.token": "test-token",
      "workspace.active_space": SPACE_ID,
    },
    network: workspace({
      [`GET ${BASE}/search?q=release&limit=8`]: { body: searchResult },
    }),
  });

  await app.waitUntil(() => app.shows("id:global-search-button"));
  await app.press("id:global-search-button");
  await app.waitFor("id:global-search-dialog");
  await app.waitFor("id:global-search-hint");
  await app.type("id:global-search-input", "release");
  await app.waitUntil(() =>
    app
      .requests()
      .some((request) => request.url === `${BASE}/search?q=release&limit=8`),
  );
  await app.waitFor(`id:search-session-${SESSION_BETA.id}`);

  expect(app.texts()).toContain("会话（1）");
  expect(app.texts()).toContain("项目（1）");
  expect(app.texts()).toContain("页面（1）");
  expect(app.texts()).toContain("文件（2）");
  expect(app.texts()).toContain("知识库片段（1）");
  expect(app.texts()).toContain("Release plan");
  expect(app.texts()).toContain("release.pdf");
  expect(app.texts()).toContain("Release guide");
  expect(app.texts()).toContain("release checklist snippet");

  await app.press(`id:search-session-${SESSION_BETA.id}`);
  await app.waitUntil(() =>
    app
      .requests()
      .some(
        (request) =>
          request.method === "GET" &&
          request.url === `${BASE}/sessions/${SESSION_BETA.id}/messages?limit=200`,
      ),
  );
  await app.waitUntil(() => !app.shows("id:global-search-dialog"));

  await app.press("id:global-search-button");
  await app.waitFor("id:global-search-dialog");
  await app.type("id:global-search-input", "release");
  await app.waitFor(`id:search-file-${FILE_ID}`);
  await app.press(`id:search-file-${FILE_ID}`);
  await app.waitFor("id:space-dialog");
  await app.waitUntil(() => app.shows(`id:file-library-row-${FILE_ID}`));
});
