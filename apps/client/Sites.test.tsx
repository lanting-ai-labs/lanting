import { expect, open, test } from "nsh/test";
import type { StubRequest, StubResponse } from "nsh/test";

import {
  MODELS,
  PROJECT_ALPHA,
  SESSION_ALPHA,
  SESSION_BETA,
  USAGE_SUMMARY,
} from "./src/api-fixtures";
import type { Artifact, Site } from "./src/api";

const BASE = "https://api.lanting.example";
const SPACE_ID = "00000000-0000-0000-0000-000000000af1";
const USER_ID = "00000000-0000-0000-0000-000000000af2";
const MESSAGE_ID = "00000000-0000-0000-0000-000000000ab1";
const ARTIFACT_ID = "00000000-0000-0000-0000-000000000aa1";
const IMPORTED_ARTIFACT_ID = "00000000-0000-0000-0000-000000000aa2";
const SITE_SLUG = "f".repeat(32);

type Routes = Record<
  string,
  StubResponse | ((request: StubRequest) => StubResponse | Promise<StubResponse>)
>;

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
        tenant_id: "00000000-0000-0000-0000-000000000af0",
        memberships: [{ space_id: SPACE_ID, space_name: "General", role: "owner" }],
        preferences: {},
      },
    },
    [`GET ${BASE}/sessions`]: { body: [SESSION_ALPHA, SESSION_BETA] },
    [`GET ${BASE}/sessions/${SESSION_ALPHA.id}/messages?limit=200`]: {
      body: [
        {
          id: MESSAGE_ID,
          session_id: SESSION_ALPHA.id,
          role: "assistant",
          parts: [{ type: "text", text: "<h1>Hello</h1>" }],
        },
      ],
    },
    [`GET ${BASE}/sessions/${SESSION_BETA.id}/messages?limit=200`]: { body: [] },
    [`GET ${BASE}/sessions/${SESSION_ALPHA.id}/feedback`]: { body: [] },
    [`GET ${BASE}/projects`]: { body: [PROJECT_ALPHA] },
    [`GET ${BASE}/models`]: { body: MODELS },
    [`GET ${BASE}/usage`]: { body: USAGE_SUMMARY },
    [`GET ${BASE}/notifications?limit=50`]: { body: [] },
    ...overrides,
  };
}

test("可以把画布发布为网站、复制链接、更新并下线", async () => {
  let current: Artifact | null = null;
  let currentSite: Site | null = null;
  const app = await open("./App.tsx", {
    width: 1280,
    height: 800,
    platform: "macos",
    storage: {
      "auth.token": "test-token",
      "workspace.active_space": SPACE_ID,
    },
    network: workspace({
      [`GET ${BASE}/sessions/${SESSION_ALPHA.id}/artifacts`]: () => ({
        body: current ? [current] : [],
      }),
      [`POST ${BASE}/sessions/${SESSION_ALPHA.id}/artifacts`]: (request) => {
        const body = JSON.parse(request.body ?? "{}");
        current = {
          id: ARTIFACT_ID,
          session_id: SESSION_ALPHA.id,
          message_id: body.message_id,
          title: body.title,
          kind: body.kind,
          language: body.language,
          content: body.content,
          version: 1,
        };
        return { status: 201, body: current };
      },
      [`GET ${BASE}/artifacts/${ARTIFACT_ID}/site`]: () => ({
        body: currentSite,
      }),
      [`POST ${BASE}/artifacts/${ARTIFACT_ID}/site`]: (request) => {
        const body = JSON.parse(request.body ?? "{}");
        currentSite = {
          id: "00000000-0000-0000-0000-000000000ac1",
          artifact_id: ARTIFACT_ID,
          slug: SITE_SLUG,
          title: body.title || (current as Artifact).title,
          description: body.description ?? "",
          kind: "code",
          language: "html",
          artifact_version: current?.version ?? 1,
          path: `/sites/${SITE_SLUG}`,
          published_at: "2026-01-01T09:00:00Z",
          created_at: "2026-01-01T09:00:00Z",
          updated_at: "2026-01-01T09:00:00Z",
        };
        return { body: currentSite };
      },
      [`DELETE ${BASE}/artifacts/${ARTIFACT_ID}/site`]: () => {
        currentSite = null;
        return { status: 204 };
      },
    }),
  });

  await app.waitFor(`id:canvas-message-${MESSAGE_ID}`);
  await app.press(`id:canvas-message-${MESSAGE_ID}`);
  await app.waitFor("id:canvas-dialog");
  await app.waitFor("id:artifact-site");
  await app.press("id:artifact-site");
  await app.waitFor("id:site-dialog");
  await app.waitFor("id:site-title");
  await app.clear("id:site-description");
  await app.type("id:site-description", "Landing page");
  await app.press("id:site-publish");
  await app.waitFor("id:site-url");
  await app.press("id:site-copy");
  expect(app.clipboard()).toContain(`${BASE}/sites/${SITE_SLUG}`);

  await app.press("id:site-publish");
  await app.waitUntil(
    () =>
      app
        .requests()
        .filter(
          (request) =>
            request.method === "POST" &&
            request.url === `${BASE}/artifacts/${ARTIFACT_ID}/site`,
        ).length >= 2,
  );

  await app.press("id:site-unpublish");
  await app.waitUntil(() =>
    app
      .requests()
      .some(
        (request) =>
          request.method === "DELETE" &&
          request.url === `${BASE}/artifacts/${ARTIFACT_ID}/site`,
      ),
  );
});

test("可以通过 /sites/ 链接 Remix 网站并打开可编辑画布", async () => {
  const importedArtifact: Artifact = {
    id: IMPORTED_ARTIFACT_ID,
    session_id: SESSION_BETA.id,
    title: "Remixed site",
    kind: "code",
    language: "html",
    content: "<h1>Remixed</h1>",
    version: 1,
  };
  const app = await open("./App.tsx", {
    width: 1280,
    height: 800,
    platform: "macos",
    storage: {
      "auth.token": "test-token",
      "workspace.active_space": SPACE_ID,
    },
    network: workspace({
      [`POST ${BASE}/sites/${SITE_SLUG}/remix`]: {
        status: 201,
        body: { session: SESSION_BETA, artifact: importedArtifact },
      },
    }),
  });

  await app.press("id:import-share");
  await app.waitFor("id:import-share-dialog");
  await app.type("id:import-share-input", `${BASE}/sites/${SITE_SLUG}`);
  await app.press("id:import-share-confirm");
  await app.waitUntil(() =>
    app
      .requests()
      .some(
        (request) =>
          request.method === "POST" &&
          request.url === `${BASE}/sites/${SITE_SLUG}/remix`,
      ),
  );
  await app.waitFor("id:canvas-dialog");
  await app.waitFor("id:artifact-editor");
  expect(app.value("id:artifact-editor")).toContain("Remixed");
});

test("Space 网站页签列出已发布站点并可打开", async () => {
  const site: Site = {
    id: "00000000-0000-0000-0000-000000000ac2",
    artifact_id: ARTIFACT_ID,
    slug: SITE_SLUG,
    title: "Published landing",
    description: "Landing page",
    kind: "code",
    language: "html",
    artifact_version: 1,
    path: `/sites/${SITE_SLUG}`,
    published_at: "2026-01-01T09:00:00Z",
    created_at: "2026-01-01T09:00:00Z",
    updated_at: "2026-01-01T09:00:00Z",
  };
  const app = await open("./App.tsx", {
    width: 1280,
    height: 800,
    platform: "macos",
    storage: {
      "auth.token": "test-token",
      "workspace.active_space": SPACE_ID,
    },
    network: workspace({
      [`GET ${BASE}/sites`]: { body: [site] },
      [`GET ${BASE}/artifacts/${ARTIFACT_ID}`]: {
        body: {
          id: ARTIFACT_ID,
          session_id: SESSION_ALPHA.id,
          title: "Landing",
          kind: "code",
          language: "html",
          content: "<h1>Hello</h1>",
          version: 1,
        },
      },
    }),
  });

  await app.press("id:open-space");
  await app.waitFor("id:space-dialog");
  await app.press("id:space-tab-sites");
  await app.waitFor(`id:space-site-${site.id}`);
  expect(app.texts()).toContain("Published landing");
  await app.press(`id:space-site-open-${site.id}`);
  await app.waitUntil(() =>
    app.openedUrls().includes(`${BASE}/sites/${SITE_SLUG}`),
  );
});
