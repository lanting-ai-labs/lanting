import { expect, open, test } from "nsh/test";

import {
  MODELS,
  PROJECT_ALPHA,
  SESSION_ALPHA,
  SESSION_ALPHA_ID,
  USAGE_SUMMARY,
} from "./src/api-fixtures";
import { COMPLETED_RUN_FRAMES, RUN_ID } from "./src/gateway-frames";

const BASE = "https://api.lanting.example";
const SPACE_ID = "00000000-0000-0000-0000-0000000008e1";
const USER_ID = "00000000-0000-0000-0000-0000000008e2";
const SERVER_ID = "00000000-0000-0000-0000-0000000008e3";

test("对话中可以为单次 run 选择 MCP 连接器账号", async () => {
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
          email: "member",
          display_name: "Member",
          tenant_id: "00000000-0000-0000-0000-0000000008e0",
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
      [`GET ${BASE}/collections`]: { body: [] },
      [`GET ${BASE}/files?limit=200`]: { body: [] },
      [`GET ${BASE}/mcp-servers`]: {
        body: [
          {
            id: SERVER_ID,
            name: "docs",
            transport: "http",
            endpoint: "https://mcp.example.invalid/docs",
            has_bearer: false,
            oauth_enabled: true,
            oauth_connected: true,
            oauth_connections: [
              {
                id: "personal",
                label: "个人",
                account_hint: "personal.example.invalid",
                is_default: true,
              },
              {
                id: "work",
                label: "工作",
                account_hint: "work.example.invalid",
                is_default: false,
              },
            ],
            oauth_default_connection_id: "personal",
            allowed_tools: [],
            approval_policy: "ask",
            enabled: true,
          },
        ],
      },
      [`POST ${BASE}/sessions/${SESSION_ALPHA_ID}/runs`]: {
        status: 201,
        body: { id: RUN_ID, session_id: SESSION_ALPHA_ID, status: "queued" },
      },
      [`GET ${BASE}/runs/${RUN_ID}/events?from_seq=0`]: {
        headers: { "content-type": "text/event-stream" },
        body: COMPLETED_RUN_FRAMES,
      },
    },
  });

  await app.waitFor(`id:session-row-${SESSION_ALPHA_ID}`);
  await app.type("id:message-input", "@mcp");
  await app.waitFor("id:composer-context-menu");
  await app.press("id:composer-context-manage-mcp");
  await app.waitFor("id:mcp-account-panel");
  await app.waitFor(`id:mcp-account-server-${SERVER_ID}`);
  await app.press("id:mcp-account-panel-close");

  await app.clear("id:message-input");
  await app.type("id:message-input", "@mcp");
  await app.waitFor(
    `id:composer-context-option-mcp-${SERVER_ID}-work`,
  );
  await app.press(`id:composer-context-option-mcp-${SERVER_ID}-work`);
  await app.waitFor(`id:composer-context-chip-mcp-${SERVER_ID}`);
  expect(app.value("id:message-input")).toBe("");
  await app.type("id:message-input", "summarize work docs");
  await app.press("id:send-message");
  await app.waitUntil(() =>
    app
      .requests()
      .some(
        (request) =>
          request.method === "POST" &&
          request.url === `${BASE}/sessions/${SESSION_ALPHA_ID}/runs`,
      ),
  );
  const run = app
    .requests()
    .find(
      (request) =>
        request.method === "POST" &&
        request.url === `${BASE}/sessions/${SESSION_ALPHA_ID}/runs`,
    );
  const body = JSON.parse(run?.body ?? "{}") as {
    mcp_accounts?: Array<{ server_id: string; connection_id: string }>;
  };
  expect(body.mcp_accounts).toEqual([
    { server_id: SERVER_ID, connection_id: "work" },
  ]);
});
