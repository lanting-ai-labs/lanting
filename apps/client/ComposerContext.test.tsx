import { expect, open, test } from "nsh/test";
import type { StubRequest, StubResponse } from "nsh/test";

import {
  MODELS,
  PROJECT_ALPHA,
  SESSION_ALPHA,
  SESSION_ALPHA_ID,
  USAGE_SUMMARY,
} from "./src/api-fixtures";
import {
  RUN_COMPLETED_FRAME,
  RUN_ID,
  RUN_STARTED_FRAME,
} from "./src/gateway-frames";

const BASE = "https://api.lanting.example";
const SPACE_ID = "00000000-0000-0000-0000-000000000c01";
const USER_ID = "00000000-0000-0000-0000-000000000c02";
const AGENT_ID = "00000000-0000-0000-0000-000000000c03";
const DISABLED_AGENT_ID = "00000000-0000-0000-0000-000000000c04";
const COLLECTION_A = "00000000-0000-0000-0000-000000000c05";
const COLLECTION_B = "00000000-0000-0000-0000-000000000c06";
const MCP_SERVER_ID = "00000000-0000-0000-0000-000000000c07";
const BRANCH_ID = "00000000-0000-0000-0000-000000000c08";
const USER_MESSAGE_ID = "00000000-0000-0000-0000-000000000c09";
const ASSISTANT_MESSAGE_ID = "00000000-0000-0000-0000-000000000c0a";

type Routes = Record<
  string,
  StubResponse | ((request: StubRequest) => StubResponse | Promise<StubResponse>)
>;

const AGENT = {
  id: AGENT_ID,
  name: "researcher",
  description: "Research helper",
  system_prompt: "be concise",
  model: "mock-model",
  tools: [],
  skills: [],
  budget: {},
  conversation_starters: [],
  knowledge_collection_ids: [COLLECTION_A],
  actions: [],
  version: 1,
  enabled: true,
};

const DISABLED_AGENT = {
  ...AGENT,
  id: DISABLED_AGENT_ID,
  name: "retired-agent",
  enabled: false,
};

const COLLECTION_ONE = {
  id: COLLECTION_A,
  name: "Handbook",
  project_id: null,
  created_at: "2023-11-14T22:13:20Z",
};

const COLLECTION_TWO = {
  id: COLLECTION_B,
  name: "Runbooks",
  project_id: null,
  created_at: "2023-11-14T22:13:20Z",
};

const MCP_SERVER = {
  id: MCP_SERVER_ID,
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
        tenant_id: "00000000-0000-0000-0000-000000000c00",
        memberships: [
          { space_id: SPACE_ID, space_name: "General", role: "owner" },
        ],
        preferences: {},
      },
    },
    [`GET ${BASE}/sessions`]: { body: [SESSION_ALPHA] },
    [`GET ${BASE}/sessions/${SESSION_ALPHA_ID}/messages?limit=200`]: {
      body: [],
    },
    [`GET ${BASE}/sessions/${SESSION_ALPHA_ID}/feedback`]: { body: [] },
    [`GET ${BASE}/projects`]: { body: [PROJECT_ALPHA] },
    [`GET ${BASE}/models`]: { body: MODELS },
    [`GET ${BASE}/usage`]: { body: USAGE_SUMMARY },
    [`GET ${BASE}/agents`]: { body: [AGENT, DISABLED_AGENT] },
    [`GET ${BASE}/collections`]: {
      body: [COLLECTION_ONE, COLLECTION_TWO],
    },
    [`GET ${BASE}/files?limit=200`]: { body: [] },
    [`GET ${BASE}/mcp-servers`]: { body: [MCP_SERVER] },
    ...overrides,
  };
}

test("@Agent 选择停用项被过滤，键盘或点击选择后随 run 发送 agent_id 且芯片可移除", async () => {
  const runBodies: Record<string, unknown>[] = [];
  const app = await open("./App.tsx", {
    width: 1280,
    height: 800,
    platform: "macos",
    storage: {
      "auth.token": "test-token",
      "workspace.active_space": SPACE_ID,
    },
    network: workspace({
      [`POST ${BASE}/sessions/${SESSION_ALPHA_ID}/runs`]: (request) => {
        runBodies.push(JSON.parse(request.body ?? "{}"));
        return {
          status: 201,
          body: {
            id: RUN_ID,
            session_id: SESSION_ALPHA_ID,
            status: "queued",
          },
        };
      },
      [`GET ${BASE}/runs/${RUN_ID}/events?from_seq=0`]: {
        headers: { "content-type": "text/event-stream" },
        body: RUN_STARTED_FRAME + RUN_COMPLETED_FRAME,
      },
    }),
  });

  await app.waitFor(`id:session-row-${SESSION_ALPHA_ID}`);
  await app.press(`id:session-title-${SESSION_ALPHA_ID}`);
  await app.type("id:message-input", "@Agent");
  await app.waitFor("id:composer-context-menu");
  await app.waitFor(`id:composer-context-option-agent-${AGENT_ID}`);
  expect(
    app.shows(`id:composer-context-option-agent-${DISABLED_AGENT_ID}`),
  ).toBe(false);

  await app.keyboard.press("enter");
  await app.waitFor(`id:composer-context-chip-agent-${AGENT_ID}`);
  expect(app.value("id:message-input")).toBe("");

  await app.press(`id:composer-context-remove-agent-${AGENT_ID}`);
  await app.waitFor(`id:composer-context-chip-agent-${AGENT_ID}`, {
    state: "gone",
  });

  await app.type("id:message-input", "@researcher");
  await app.waitFor(`id:composer-context-option-agent-${AGENT_ID}`);
  await app.press(`id:composer-context-option-agent-${AGENT_ID}`);
  await app.waitFor(`id:composer-context-chip-agent-${AGENT_ID}`);
  await app.type("id:message-input", "@知识");
  await app.waitFor(`id:composer-context-option-knowledge-${COLLECTION_A}`);
  expect(
    app.shows(`id:composer-context-option-knowledge-${COLLECTION_B}`),
  ).toBe(false);
  await app.clear("id:message-input");
  await app.type("id:message-input", "summarize this");
  await app.press("id:send-message");
  await app.waitUntil(() => runBodies.length === 1);
  expect(runBodies[0]?.agent_id).toBe(AGENT_ID);
});

test("@知识集合可多选，并同时随 run 与 branch 发送 knowledge_collection_ids", async () => {
  const runBodies: Record<string, unknown>[] = [];
  const branchBodies: Record<string, unknown>[] = [];
  const messages = [
    {
      id: USER_MESSAGE_ID,
      session_id: SESSION_ALPHA_ID,
      role: "user",
      parts: [{ type: "text", text: "original question" }],
    },
    {
      id: ASSISTANT_MESSAGE_ID,
      session_id: SESSION_ALPHA_ID,
      role: "assistant",
      parts: [{ type: "text", text: "old answer" }],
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
    network: workspace({
      [`GET ${BASE}/sessions/${SESSION_ALPHA_ID}/messages?limit=200`]: {
        body: messages,
      },
      [`POST ${BASE}/sessions/${SESSION_ALPHA_ID}/runs`]: (request) => {
        runBodies.push(JSON.parse(request.body ?? "{}"));
        return {
          status: 201,
          body: {
            id: RUN_ID,
            session_id: SESSION_ALPHA_ID,
            status: "queued",
          },
        };
      },
      [`POST ${BASE}/sessions/${SESSION_ALPHA_ID}/branches`]: (request) => {
        branchBodies.push(JSON.parse(request.body ?? "{}"));
        return {
          status: 201,
          body: {
            session: {
              id: BRANCH_ID,
              title: SESSION_ALPHA.title,
              pinned: false,
              archived: false,
              temporary: false,
              project_id: null,
            },
            run: { id: RUN_ID, session_id: BRANCH_ID, status: "queued" },
          },
        };
      },
      [`GET ${BASE}/sessions/${BRANCH_ID}/messages?limit=200`]: { body: [] },
      [`GET ${BASE}/sessions/${BRANCH_ID}/feedback`]: { body: [] },
      [`GET ${BASE}/runs/${RUN_ID}/events?from_seq=0`]: {
        headers: { "content-type": "text/event-stream" },
        body: RUN_STARTED_FRAME + RUN_COMPLETED_FRAME,
      },
    }),
  });

  await app.waitFor("text:old answer");
  await app.type("id:message-input", "@知识");
  await app.waitFor(`id:composer-context-option-knowledge-${COLLECTION_A}`);
  await app.press(`id:composer-context-option-knowledge-${COLLECTION_A}`);
  await app.waitFor(`id:composer-context-chip-knowledge-${COLLECTION_A}`);

  await app.type("id:message-input", "@知识");
  await app.waitFor(`id:composer-context-option-knowledge-${COLLECTION_B}`);
  await app.press(`id:composer-context-option-knowledge-${COLLECTION_B}`);
  await app.waitFor(`id:composer-context-chip-knowledge-${COLLECTION_B}`);

  await app.type("id:message-input", "answer with both collections");
  await app.press("id:send-message");
  await app.waitUntil(() => runBodies.length === 1);
  expect(runBodies[0]?.knowledge_collection_ids).toEqual([
    COLLECTION_A,
    COLLECTION_B,
  ]);
  await app.waitFor("id:send-message");

  await app.press(`id:regenerate-message-${ASSISTANT_MESSAGE_ID}`);
  await app.waitUntil(() => branchBodies.length === 1);
  expect(branchBodies[0]?.knowledge_collection_ids).toEqual([
    COLLECTION_A,
    COLLECTION_B,
  ]);
});

test("生成中入队时快照 Agent、MCP 与知识集合，之后修改当前选择不影响排队消息", async () => {
  const runBodies: Record<string, unknown>[] = [];
  let eventReads = 0;
  const app = await open("./App.tsx", {
    width: 1280,
    height: 800,
    platform: "macos",
    storage: {
      "auth.token": "test-token",
      "workspace.active_space": SPACE_ID,
    },
    network: workspace({
      [`POST ${BASE}/sessions/${SESSION_ALPHA_ID}/runs`]: (request) => {
        runBodies.push(JSON.parse(request.body ?? "{}"));
        return {
          status: 201,
          body: {
            id: RUN_ID,
            session_id: SESSION_ALPHA_ID,
            status: "queued",
          },
        };
      },
      [`GET ${BASE}/runs/${RUN_ID}/events?from_seq=0`]: () => {
        eventReads += 1;
        return {
          headers: { "content-type": "text/event-stream" },
          body: eventReads === 1 ? RUN_STARTED_FRAME : RUN_COMPLETED_FRAME,
          ...(eventReads === 1
            ? {
                parts: [
                  { body: RUN_COMPLETED_FRAME, delay: 900 },
                ],
              }
            : {}),
        };
      },
    }),
  });

  await app.waitFor(`id:session-row-${SESSION_ALPHA_ID}`);
  await app.press(`id:session-title-${SESSION_ALPHA_ID}`);

  await app.type("id:message-input", "@researcher");
  await app.waitFor(`id:composer-context-option-agent-${AGENT_ID}`);
  await app.press(`id:composer-context-option-agent-${AGENT_ID}`);
  await app.waitFor(`id:composer-context-chip-agent-${AGENT_ID}`);

  await app.type("id:message-input", "@知识");
  await app.waitFor(`id:composer-context-option-knowledge-${COLLECTION_A}`);
  await app.press(`id:composer-context-option-knowledge-${COLLECTION_A}`);
  await app.waitFor(`id:composer-context-chip-knowledge-${COLLECTION_A}`);

  await app.type("id:message-input", "@mcp");
  await app.waitFor(`id:composer-context-option-mcp-${MCP_SERVER_ID}-work`);
  await app.press(`id:composer-context-option-mcp-${MCP_SERVER_ID}-work`);
  await app.waitFor(`id:composer-context-chip-mcp-${MCP_SERVER_ID}`);

  await app.type("id:message-input", "first request");
  await app.press("id:send-message");
  await app.waitFor("id:stop-run");
  await app.type("id:message-input", "queued with old context");
  await app.waitFor("id:queue-message");
  await app.press("id:queue-message");
  await app.waitFor("id:message-queue");

  await app.press(`id:composer-context-remove-agent-${AGENT_ID}`);
  await app.waitFor(`id:composer-context-chip-agent-${AGENT_ID}`, {
    state: "gone",
  });
  await app.press(`id:composer-context-remove-knowledge-${COLLECTION_A}`);
  await app.waitFor(`id:composer-context-chip-knowledge-${COLLECTION_A}`, {
    state: "gone",
  });
  await app.press(`id:composer-context-remove-mcp-${MCP_SERVER_ID}`);
  await app.waitFor(`id:composer-context-chip-mcp-${MCP_SERVER_ID}`, {
    state: "gone",
  });

  await app.waitUntil(() => runBodies.length === 2);
  expect(runBodies[0]?.agent_id).toBe(AGENT_ID);
  expect(runBodies[0]?.knowledge_collection_ids).toEqual([COLLECTION_A]);
  expect(runBodies[0]?.mcp_accounts).toEqual([
    { server_id: MCP_SERVER_ID, connection_id: "work" },
  ]);
  expect(runBodies[1]?.input).toEqual({
    type: "text",
    text: "queued with old context",
  });
  expect(runBodies[1]?.agent_id).toBe(AGENT_ID);
  expect(runBodies[1]?.knowledge_collection_ids).toEqual([COLLECTION_A]);
  expect(runBodies[1]?.mcp_accounts).toEqual([
    { server_id: MCP_SERVER_ID, connection_id: "work" },
  ]);
});

test("文件库上下文选择会去重并遵守 8 个附件上限", async () => {
  const files = Array.from({ length: 9 }, (_, index) => ({
    id: `00000000-0000-0000-0000-000000000d${String(index).padStart(2, "0")}`,
    name: `f${index}.txt`,
    mime: "text/plain",
    kind: "text",
    byte_size: 12,
    created_at: "2023-11-14T22:13:20Z",
  }));
  const app = await open("./App.tsx", {
    width: 1280,
    height: 800,
    platform: "macos",
    storage: {
      "auth.token": "test-token",
      "workspace.active_space": SPACE_ID,
    },
    network: workspace({
      [`GET ${BASE}/files?limit=200`]: { body: files },
    }),
  });

  await app.waitFor(`id:session-row-${SESSION_ALPHA_ID}`);
  await app.press(`id:session-title-${SESSION_ALPHA_ID}`);

  await app.type("id:message-input", "@f0");
  await app.waitFor(`id:composer-context-option-file-${files[0].id}`);
  await app.press(`id:composer-context-option-file-${files[0].id}`);
  await app.waitFor("id:pending-attachment-0");
  await app.waitFor(`id:composer-context-chip-file-${files[0].id}`);

  await app.type("id:message-input", "@f0");
  await app.waitFor(`id:composer-context-option-file-${files[0].id}`);
  await app.press(`id:composer-context-option-file-${files[0].id}`);
  expect(app.shows("id:pending-attachment-1")).toBe(false);

  for (let index = 1; index < 8; index += 1) {
    await app.type("id:message-input", `@f${index}`);
    await app.waitFor(`id:composer-context-option-file-${files[index].id}`);
    await app.press(`id:composer-context-option-file-${files[index].id}`);
    await app.waitFor(`id:pending-attachment-${index}`);
  }

  await app.type("id:message-input", "@f8");
  await app.waitFor(`id:composer-context-option-file-${files[8].id}`);
  await app.waitFor("text:最多附加 8 个文件");
  expect(app.shows("id:pending-attachment-8")).toBe(false);
});

test("群聊 @ChatGPT 不被选择器劫持，并把当前知识集合随 messages 发送", async () => {
  const group = {
    id: "group-context",
    title: "知识小组",
    group_chat: true,
    created_at: "2023-11-14T22:13:20Z",
    updated_at: "2023-11-14T22:13:20Z",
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
      [`GET ${BASE}/sessions`]: { body: [group] },
      [`GET ${BASE}/sessions/group-context/messages?limit=200`]: {
        body: [],
      },
      [`GET ${BASE}/sessions/group-context/participants`]: { body: [] },
      [`GET ${BASE}/sessions/group-context/message-authors`]: { body: [] },
      [`GET ${BASE}/sessions/group-context/reads`]: { body: [] },
      [`POST ${BASE}/sessions/group-context/messages`]: {
        status: 201,
        body: {
          message: null,
          run: {
            id: RUN_ID,
            session_id: "group-context",
            status: "queued",
          },
        },
      },
      [`GET ${BASE}/runs/${RUN_ID}/events?from_seq=0`]: {
        headers: { "content-type": "text/event-stream" },
        body: RUN_STARTED_FRAME + RUN_COMPLETED_FRAME,
      },
    }),
  });

  await app.waitFor("id:group-chat-badge");
  await app.type("id:message-input", "@知识");
  await app.waitFor(`id:composer-context-option-knowledge-${COLLECTION_A}`);
  await app.press(`id:composer-context-option-knowledge-${COLLECTION_A}`);
  await app.waitFor(`id:composer-context-chip-knowledge-${COLLECTION_A}`);

  await app.type("id:message-input", "@ChatGPT summarize with handbook");
  expect(app.shows("id:composer-context-menu")).toBe(false);
  await app.press("id:send-message");
  await app.waitUntil(() =>
    app
      .requests()
      .some(
        (request) =>
          request.method === "POST" &&
          request.url === `${BASE}/sessions/group-context/messages`,
      ),
  );
  const sent = app
    .requests()
    .find(
      (request) =>
        request.method === "POST" &&
        request.url === `${BASE}/sessions/group-context/messages`,
    );
  expect(JSON.parse(sent?.body ?? "{}")).toEqual({
    input: {
      type: "text",
      text: "@ChatGPT summarize with handbook",
    },
    knowledge_collection_ids: [COLLECTION_A],
    max_steps: 0,
  });
});
