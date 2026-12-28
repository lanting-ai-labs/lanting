import { expect, open, test } from "nsh/test";

import {
  MODELS,
  PROJECT_ALPHA,
  SESSION_ALPHA,
  SESSION_ALPHA_ID,
  USAGE_SUMMARY,
} from "./src/api-fixtures";
import type { Artifact } from "./src/api";

const BASE = "https://api.lanting.example";
const SPACE_ID = "00000000-0000-0000-0000-0000000009f1";
const USER_ID = "00000000-0000-0000-0000-0000000009f2";
const MESSAGE_ID = "00000000-0000-0000-0000-0000000009b1";
const ARTIFACT_ID = "00000000-0000-0000-0000-0000000009a1";

test("助手消息可以保存到画布并继续编辑版本", async () => {
  let current: Artifact | null = null;
  const shareId = "00000000-0000-0000-0000-0000000009c1";
  const shareToken = "e".repeat(64);
  const exportToken = "d".repeat(64);
  let shares: Array<{
    id: string;
    artifact_id: string;
    created_at: string;
    revoked_at?: string | null;
  }> = [];
  let versions = [
    {
      version: 2,
      title: "Edited release plan",
      language: "markdown",
      content: "# Release plan\n\nFirst draft",
      created_at: "2023-11-14T22:14:20Z",
    },
    {
      version: 1,
      title: "Release plan",
      language: "markdown",
      content: "# Release plan\n\nFirst draft",
      created_at: "2023-11-14T22:13:20Z",
    },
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
          tenant_id: "00000000-0000-0000-0000-0000000009f0",
          memberships: [{ space_id: SPACE_ID, space_name: "General", role: "owner" }],
          preferences: {},
        },
      },
      [`GET ${BASE}/sessions`]: { body: [SESSION_ALPHA] },
      [`GET ${BASE}/sessions/${SESSION_ALPHA_ID}/messages?limit=200`]: {
        body: [
          {
            id: MESSAGE_ID,
            session_id: SESSION_ALPHA_ID,
            role: "assistant",
            parts: [{ type: "text", text: "# Release plan\n\nFirst draft" }],
          },
        ],
      },
      [`GET ${BASE}/sessions/${SESSION_ALPHA_ID}/feedback`]: { body: [] },
      [`GET ${BASE}/sessions/${SESSION_ALPHA_ID}/artifacts`]: {
        body: current ? [current] : [],
      },
      [`GET ${BASE}/projects`]: { body: [PROJECT_ALPHA] },
      [`GET ${BASE}/models`]: { body: MODELS },
      [`GET ${BASE}/usage`]: { body: USAGE_SUMMARY },
      [`POST ${BASE}/sessions/${SESSION_ALPHA_ID}/artifacts`]: (request) => {
        const body = JSON.parse(request.body ?? "{}");
        current = {
          id: ARTIFACT_ID,
          session_id: SESSION_ALPHA_ID,
          message_id: body.message_id,
          title: body.title,
          kind: body.kind,
          language: body.language,
          content: body.content,
          version: 1,
        };
        return { status: 201, body: current };
      },
      [`PATCH ${BASE}/artifacts/${ARTIFACT_ID}`]: (request) => {
        const body = JSON.parse(request.body ?? "{}");
        current = {
          ...(current as Artifact),
          ...body,
          version: 2,
        };
        return { body: current };
      },
      [`GET ${BASE}/artifacts/${ARTIFACT_ID}/versions`]: () => ({
        body: versions,
      }),
      [`POST ${BASE}/artifacts/${ARTIFACT_ID}/versions/1/restore`]: () => {
        current = {
          ...(current as Artifact),
          title: "Release plan",
          content: "# Release plan\n\nFirst draft",
          version: 3,
        };
        versions = [
          {
            version: 3,
            title: "Release plan",
            language: "markdown",
            content: "# Release plan\n\nFirst draft",
            created_at: "2023-11-14T22:15:20Z",
          },
          ...versions,
        ];
        return { body: current };
      },
      [`GET ${BASE}/artifacts/${ARTIFACT_ID}/shares`]: () => ({ body: shares }),
      [`POST ${BASE}/artifacts/${ARTIFACT_ID}/shares`]: () => {
        const share = {
          id: shareId,
          artifact_id: ARTIFACT_ID,
          created_at: "2023-11-14T22:13:20Z",
        };
        shares = [share];
        return {
          status: 201,
          body: {
            share,
            token: shareToken,
            path: `/artifact-shares/${shareToken}`,
          },
        };
      },
      [`POST ${BASE}/artifacts/${ARTIFACT_ID}/exports`]: () => ({
        status: 201,
        body: {
          artifact_id: ARTIFACT_ID,
          format: "original",
          filename: "Edited release plan.md",
          mime: "text/markdown; charset=utf-8",
          path: `/artifact-exports/${exportToken}`,
          expires_at: "2023-11-14T22:18:20Z",
        },
      }),
      [`DELETE ${BASE}/artifact-shares/${shareId}`]: () => {
        shares = shares.map((share) => ({
          ...share,
          revoked_at: "2023-11-14T22:14:20Z",
        }));
        return { body: shares[0] };
      },
    },
  });

  await app.waitFor(`id:canvas-message-${MESSAGE_ID}`);
  await app.press(`id:canvas-message-${MESSAGE_ID}`);
  await app.waitFor("id:canvas-dialog");
  await app.waitFor("id:artifact-title-input");

  const created = app
    .requests()
    .find((request) => request.method === "POST" && request.url.endsWith("/artifacts"));
  const createdBody = JSON.parse(created?.body ?? "{}");
  expect(createdBody.message_id).toBe(MESSAGE_ID);
  expect(createdBody.content).toContain("First draft");

  await app.clear("id:artifact-title-input");
  await app.type("id:artifact-title-input", "Edited release plan");
  await app.press("id:artifact-save");
  await app.waitFor("text:已保存为版本 2");
  await app.press("id:artifact-copy");
  await app.waitFor("text:画布内容已复制");
  expect(app.clipboardItem()?.text).toContain("First draft");

  await app.press("id:artifact-download");
  await app.waitUntil(() =>
    app.openedUrls().includes(`${BASE}/artifact-exports/${exportToken}`),
  );
  expect(app.texts()).toContain("已打开下载：Edited release plan.md");
  const exportRequest = app
    .requests()
    .find(
      (request) =>
        request.method === "POST" &&
        request.url === `${BASE}/artifacts/${ARTIFACT_ID}/exports`,
    );
  expect(JSON.parse(exportRequest?.body ?? "{}")).toEqual({ format: "original" });

  await app.press("id:artifact-history");
  await app.waitFor("id:artifact-history-dialog");
  await app.waitFor("id:artifact-restore-1");
  await app.press("id:artifact-restore-1");
  await app.waitFor("text:已恢复为版本 3");
  expect(app.value("id:artifact-title-input")).toBe("Release plan");
  expect(app.value("id:artifact-editor")).toContain("First draft");
  await app.press("id:artifact-history-close");

  await app.press("id:artifact-share");
  await app.waitFor("id:artifact-share-dialog");
  await app.press("id:artifact-share-create");
  await app.waitFor("id:artifact-share-link");
  expect(app.texts()).toContain(`${BASE}/artifact-shares/${shareToken}`);
  await app.press("id:artifact-share-copy");
  expect(app.clipboardItem()?.text).toBe(
    `${BASE}/artifact-shares/${shareToken}`,
  );
  app.onDialog(() => "撤销");
  await app.press(`id:artifact-share-revoke-${shareId}`);
  await app.waitFor("text:链接已撤销");
});

test("可以通过画布分享链接导入并打开副本", async () => {
  const token = "f".repeat(64);
  const importedSessionId = "00000000-0000-0000-0000-0000000009d1";
  const importedArtifact: Artifact = {
    id: "00000000-0000-0000-0000-0000000009d2",
    session_id: importedSessionId,
    title: "Imported canvas",
    kind: "document",
    language: "markdown",
    content: "# Shared draft",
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
    network: {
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
      [`GET ${BASE}/sessions/${SESSION_ALPHA_ID}/messages?limit=200`]: { body: [] },
      [`GET ${BASE}/sessions/${SESSION_ALPHA_ID}/feedback`]: { body: [] },
      [`GET ${BASE}/sessions/${SESSION_ALPHA_ID}/artifacts`]: { body: [] },
      [`GET ${BASE}/projects`]: { body: [PROJECT_ALPHA] },
      [`GET ${BASE}/models`]: { body: MODELS },
      [`GET ${BASE}/usage`]: { body: USAGE_SUMMARY },
      [`POST ${BASE}/artifact-shares/${token}/import`]: {
        status: 201,
        body: {
          session: {
            ...SESSION_ALPHA,
            id: importedSessionId,
            title: "Imported canvas",
          },
          artifact: importedArtifact,
        },
      },
      [`GET ${BASE}/sessions/${importedSessionId}/messages?limit=200`]: { body: [] },
      [`GET ${BASE}/sessions/${importedSessionId}/feedback`]: { body: [] },
      [`GET ${BASE}/sessions/${importedSessionId}/family`]: {
        body: [{ ...SESSION_ALPHA, id: importedSessionId, title: "Imported canvas" }],
      },
      [`GET ${BASE}/sessions/${importedSessionId}/artifacts`]: {
        body: [importedArtifact],
      },
    },
  });

  await app.press("id:import-share");
  await app.waitFor("id:import-share-dialog");
  await app.type(
    "id:import-share-input",
    `${BASE}/artifact-shares/${token}`,
  );
  await app.press("id:import-share-confirm");
  await app.waitFor("id:canvas-dialog");
  expect(app.value("id:artifact-title-input")).toBe("Imported canvas");
  expect(app.value("id:artifact-editor")).toContain("# Shared draft");
  expect(
    app
      .requests()
      .some(
        (request) =>
          request.method === "POST" &&
          request.url === `${BASE}/artifact-shares/${token}/import`,
      ),
  ).toBe(true);
});
