import { expect, open, test } from "nsh/test";

import {
  MODELS,
  PROJECT_ALPHA,
  SESSION_ALPHA,
  SESSION_ALPHA_ID,
  USAGE_SUMMARY,
} from "./src/api-fixtures";
import type { Artifact, ArtifactComment } from "./src/api";

const BASE = "https://api.lanting.example";
const SPACE_ID = "00000000-0000-0000-0000-000000000be1";
const USER_ID = "00000000-0000-0000-0000-000000000be2";
const ARTIFACT_ID = "00000000-0000-0000-0000-000000000bb1";
const COMMENT_ID = "00000000-0000-0000-0000-000000000bc1";

const ARTIFACT: Artifact = {
  id: ARTIFACT_ID,
  session_id: SESSION_ALPHA_ID,
  title: "Release notes",
  kind: "document",
  language: "markdown",
  content: "# Release notes\n\nLong draft",
  version: 1,
};

test("画布评论支持 @ChatGPT 触发修改、解决与删除", async () => {
  let comment: ArtifactComment | null = null;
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
          tenant_id: "00000000-0000-0000-0000-000000000be0",
          memberships: [{ space_id: SPACE_ID, space_name: "General", role: "owner" }],
          preferences: {},
        },
      },
      [`GET ${BASE}/sessions`]: { body: [SESSION_ALPHA] },
      [`GET ${BASE}/sessions/${SESSION_ALPHA_ID}/messages?limit=200`]: { body: [] },
      [`GET ${BASE}/sessions/${SESSION_ALPHA_ID}/feedback`]: { body: [] },
      [`GET ${BASE}/sessions/${SESSION_ALPHA_ID}/artifacts`]: { body: [ARTIFACT] },
      [`GET ${BASE}/artifacts/${ARTIFACT_ID}/comments`]: () => ({
        body: comment ? [comment] : [],
      }),
      [`POST ${BASE}/artifacts/${ARTIFACT_ID}/comments`]: (request) => {
        const body = JSON.parse(request.body ?? "{}");
        comment = {
          id: COMMENT_ID,
          artifact_id: ARTIFACT_ID,
          user_id: USER_ID,
          author_name: "Member",
          body: body.body,
          resolved: false,
        };
        return {
          status: 201,
          body: { comment, triggered_run_id: "run-comment-1" },
        };
      },
      [`PATCH ${BASE}/artifacts/${ARTIFACT_ID}/comments/${COMMENT_ID}`]: () => {
        comment = {
          ...(comment as ArtifactComment),
          resolved: true,
          resolved_by_user_id: USER_ID,
        };
        return { body: comment };
      },
      [`DELETE ${BASE}/artifacts/${ARTIFACT_ID}/comments/${COMMENT_ID}`]: () => {
        comment = null;
        return { status: 204 };
      },
      [`GET ${BASE}/projects`]: { body: [PROJECT_ALPHA] },
      [`GET ${BASE}/models`]: { body: MODELS },
      [`GET ${BASE}/usage`]: { body: USAGE_SUMMARY },
    },
  });

  await app.waitFor("id:open-canvas");
  await app.press("id:open-canvas");
  await app.waitFor("id:canvas-dialog");
  await app.waitUntil(
    () => app.value("id:artifact-title-input") === "Release notes",
  );
  await app.press("id:artifact-comments");
  await app.waitFor("id:artifact-comments-panel");
  await app.waitFor("id:artifact-comments-empty");

  await app.type("id:artifact-comment-input", "@ChatGPT make this shorter");
  await app.press("id:artifact-comment-send");
  await app.waitFor("id:artifact-comment-message");
  expect(app.texts()).toContain("已请求 ChatGPT 修改画布");
  await app.waitFor(`id:artifact-comment-${COMMENT_ID}`);
  expect(app.texts()).toContain("@ChatGPT make this shorter");

  await app.press(`id:artifact-comment-resolve-${COMMENT_ID}`);
  await app.waitUntil(() =>
    app.texts().some((text) => text.includes("评论已解决")),
  );
  await app.press(`id:artifact-comment-delete-${COMMENT_ID}`);
  await app.waitFor(`id:artifact-comment-${COMMENT_ID}`, { state: "gone" });
  expect(
    app
      .requests()
      .some(
        (request) =>
          request.method === "POST" &&
          request.url === `${BASE}/artifacts/${ARTIFACT_ID}/comments`,
      ),
  ).toBe(true);
});
