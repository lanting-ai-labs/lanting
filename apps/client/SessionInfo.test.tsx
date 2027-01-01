import { open, test } from "nsh/test";

import {
  MODELS,
  PROJECT_ALPHA,
  SESSION_ALPHA,
  SESSION_ALPHA_ID,
  USAGE_SUMMARY,
} from "./src/api-fixtures";
import type { Artifact, Plan } from "./src/api";

const BASE = "https://api.lanting.example";
const SPACE_ID = "00000000-0000-0000-0000-0000000012a1";
const USER_ID = "00000000-0000-0000-0000-0000000012a2";
const PLAN_ID = "00000000-0000-0000-0000-0000000012b1";
const ARTIFACT_ID = "00000000-0000-0000-0000-0000000012b2";

const PLAN: Plan = {
  id: PLAN_ID,
  session_id: SESSION_ALPHA_ID,
  title: "整理会话摘要",
  objective: "展示计划与产物",
  assumptions: [],
  status: "confirmed",
  version: 1,
  created_at: "2023-11-14T22:13:20Z",
  updated_at: "2023-11-14T22:13:20Z",
  steps: [
    {
      id: "step-1",
      position: 1,
      title: "完成右侧栏",
      detail: "",
      completion_criteria: "",
      checkpoint: false,
    },
  ],
};

const ARTIFACT: Artifact = {
  id: ARTIFACT_ID,
  session_id: SESSION_ALPHA_ID,
  title: "摘要设计稿",
  kind: "document",
  language: "markdown",
  content: "# 摘要",
  version: 2,
};

test("右上角会话信息展示更改、计划和产物，并可浏览本机全部文件", async () => {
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
          tenant_id: "00000000-0000-0000-0000-0000000012a0",
          memberships: [
            { space_id: SPACE_ID, space_name: "General", role: "owner" },
          ],
          preferences: {},
        },
      },
      [`GET ${BASE}/sessions`]: { body: [SESSION_ALPHA] },
      [`GET ${BASE}/sessions/${SESSION_ALPHA_ID}/messages?limit=200`]: {
        body: [
          {
            id: "assistant-tool",
            session_id: SESSION_ALPHA_ID,
            role: "assistant",
            parts: [
              {
                type: "tool_call",
                id: "call-write",
                name: "computer_fs",
                args: {
                  action: "write",
                  path: "src/session-panel.ts",
                  content: "export {}",
                },
              },
              {
                type: "tool_result",
                id: "call-write",
                content: "wrote src/session-panel.ts",
                is_error: false,
              },
              { type: "text", text: "已完成" },
            ],
          },
        ],
      },
      [`GET ${BASE}/sessions/${SESSION_ALPHA_ID}/plans`]: { body: [PLAN] },
      [`GET ${BASE}/sessions/${SESSION_ALPHA_ID}/goals`]: { body: [] },
      [`GET ${BASE}/sessions/${SESSION_ALPHA_ID}/artifacts`]: {
        body: [ARTIFACT],
      },
      [`GET ${BASE}/local-executor/files`]: {
        body: {
          path: "",
          entries: [
            { name: "README.md", kind: "file", size: 12 },
            { name: "src", kind: "directory", size: 0 },
          ],
        },
      },
      [`GET ${BASE}/local-executor/files/read?path=README.md`]: {
        body: { path: "README.md", content: "hello local", size: 11 },
      },
      [`GET ${BASE}/projects`]: { body: [PROJECT_ALPHA] },
      [`GET ${BASE}/models`]: { body: MODELS },
      [`GET ${BASE}/usage`]: { body: USAGE_SUMMARY },
    },
  });

  await app.waitFor("id:session-info-panel");
  await app.waitFor("text:整理会话摘要");
  await app.waitFor("text:src/session-panel.ts");
  await app.waitFor("text:摘要设计稿");

  await app.press("id:session-info-tab-files");
  await app.waitFor("text:更改文件 · 1");
  await app.press("id:session-files-mode-all");
  await app.waitFor("id:workspace-file-README.md");
  await app.press("id:workspace-file-README.md");
  await app.waitFor("id:workspace-file-preview");
  await app.waitFor("text:hello local");
});

