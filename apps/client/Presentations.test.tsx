import { expect, open, test } from "nsh/test";

import {
  MODELS,
  PROJECT_ALPHA,
  SESSION_ALPHA,
  SESSION_ALPHA_ID,
  USAGE_SUMMARY,
} from "./src/api-fixtures";

const BASE = "https://api.lanting.example";
const SPACE_ID = "00000000-0000-0000-0000-000000000ce1";
const USER_ID = "00000000-0000-0000-0000-000000000ce2";
const ARTIFACT_ID = "00000000-0000-0000-0000-000000000cb1";

test("可以创建并编辑演示文稿幻灯片", async () => {
  const createdBody: { value: Record<string, unknown> | null } = { value: null };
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
          tenant_id: "00000000-0000-0000-0000-000000000ce0",
          memberships: [{ space_id: SPACE_ID, space_name: "General", role: "owner" }],
          preferences: {},
        },
      },
      [`GET ${BASE}/sessions`]: { body: [SESSION_ALPHA] },
      [`GET ${BASE}/sessions/${SESSION_ALPHA_ID}/messages?limit=200`]: { body: [] },
      [`GET ${BASE}/sessions/${SESSION_ALPHA_ID}/feedback`]: { body: [] },
      [`GET ${BASE}/sessions/${SESSION_ALPHA_ID}/artifacts`]: { body: [] },
      [`POST ${BASE}/sessions/${SESSION_ALPHA_ID}/artifacts`]: (request) => {
        const body = JSON.parse(request.body ?? "{}") as Record<string, unknown>;
        createdBody.value = body;
        return {
          status: 201,
          body: {
            id: ARTIFACT_ID,
            session_id: SESSION_ALPHA_ID,
            title: body.title,
            kind: body.kind,
            language: body.language,
            content: body.content,
            version: 1,
          },
        };
      },
      [`GET ${BASE}/projects`]: { body: [PROJECT_ALPHA] },
      [`GET ${BASE}/models`]: { body: MODELS },
      [`GET ${BASE}/usage`]: { body: USAGE_SUMMARY },
    },
  });

  await app.waitFor("id:open-canvas");
  await app.press("id:open-canvas");
  await app.waitFor("id:canvas-dialog");
  await app.press("id:artifact-kind-select");
  await app.press("text:演示文稿");
  await app.waitFor("id:presentation-editor");
  await app.type("id:artifact-title-input", "Team deck");
  await app.type("id:slide-title-input", "Intro");
  await app.type("id:slide-body-input", "Hello world");
  await app.press("id:slide-add");
  await app.waitFor("text:幻灯片 2/2");
  await app.type("id:slide-title-input", "Next");
  await app.type("id:slide-body-input", "Details");
  await app.press("id:artifact-save");
  await app.waitUntil(() => app.texts().some((text) => text.includes("画布已创建")));

  expect(createdBody.value?.kind).toBe("presentation");
  expect(createdBody.value?.language).toBe("slides");
  const content = JSON.parse(String(createdBody.value?.content ?? "{}"));
  expect(content.slides).toEqual([
    { title: "Intro", body: "Hello world" },
    { title: "Next", body: "Details" },
  ]);

  expect(app.value("id:slide-title-input")).toBe("Intro");
  await app.press("id:slide-next");
  expect(app.value("id:slide-title-input")).toBe("Next");
});
