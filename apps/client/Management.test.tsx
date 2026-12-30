import { expect, open, test } from "nsh/test";
import type { StubRequest, StubResponse } from "nsh/test";

import {
  MODELS,
  PROJECT_ALPHA,
  PROJECT_ID,
  QUOTA_EXCEEDED_BODY,
  SESSION_ALPHA,
  SESSION_ALPHA_ID,
  SESSION_BETA,
  SESSION_BETA_ID,
  USAGE_SUMMARY,
} from "./src/api-fixtures";
import { RUN_COMPLETED_FRAME, RUN_ID, RUN_STARTED_FRAME } from "./src/gateway-frames";
import type { ProjectMember } from "./src/api";

const BASE = "https://api.lanting.example";
const SESSIONS_URL = `GET ${BASE}/sessions`;
const PROJECTS_URL = `GET ${BASE}/projects`;
const MODELS_URL = `GET ${BASE}/models`;
const USAGE_URL = `GET ${BASE}/usage`;
const SEARCH_URL = `GET ${BASE}/sessions/search?q=*`;
const CREATE_RUN_URL = `POST ${BASE}/sessions/${SESSION_ALPHA_ID}/runs`;

type Routes = Record<
  string,
  StubResponse | ((request: StubRequest) => StubResponse | Promise<StubResponse>)
>;

function patchUrl(id: string): string {
  return `PATCH ${BASE}/sessions/${id}`;
}

function baseRoutes(overrides: Routes = {}): Routes {
  return {
    [SESSIONS_URL]: { body: [SESSION_ALPHA, SESSION_BETA] },
    [`GET ${BASE}/sessions/${SESSION_ALPHA_ID}/messages?limit=200`]: { body: [] },
    [`GET ${BASE}/sessions/${SESSION_BETA_ID}/messages?limit=200`]: { body: [] },
    [PROJECTS_URL]: { body: [PROJECT_ALPHA] },
    [MODELS_URL]: { body: MODELS },
    [USAGE_URL]: { body: USAGE_SUMMARY },
    ...overrides,
  };
}

function openDesktop(overrides: Routes = {}) {
  return open("./App.tsx", {
    width: 1280,
    height: 800,
    platform: "macos",
    storage: { "auth.token": "test-token" },
    network: baseRoutes(overrides),
  });
}

test("重命名会话后列表更新", async () => {
  const app = await openDesktop({
    [patchUrl(SESSION_ALPHA_ID)]: { body: { ...SESSION_ALPHA, title: "重命名后的会话" } },
  });
  await app.waitFor(`id:session-title-${SESSION_ALPHA_ID}`);

  await app.press(`id:session-menu-${SESSION_ALPHA_ID}`);
  await app.press(`id:session-rename-${SESSION_ALPHA_ID}`);
  await app.waitFor("id:rename-input");
  await app.clear("id:rename-input");
  await app.type("id:rename-input", "重命名后的会话");
  await app.press("id:rename-save");

  await app.waitFor("text:重命名后的会话");
  expect(app.texts()).not.toContain("已有会话");

  const patch = app
    .requests()
    .find(
      (request) =>
        request.method === "PATCH" && request.url === `${BASE}/sessions/${SESSION_ALPHA_ID}`,
    );
  expect(patch).toBeDefined();
  expect(JSON.parse(patch?.body ?? "{}")).toEqual({ title: "重命名后的会话" });
});

test("可以创建群聊并选择参与者", async () => {
  const group = {
    id: "group-1",
    title: "学习小组",
    group_chat: true,
    created_at: "2026-01-01T00:00:00Z",
    updated_at: "2026-01-01T00:00:00Z",
  };
  const app = await openDesktop({
    [`GET ${BASE}/members`]: {
      body: [
        {
          user_id: "user-1",
          email: "owner@example.invalid",
          display_name: "Owner",
          role: "owner",
        },
        {
          user_id: "user-2",
          email: "member@example.invalid",
          display_name: "Member",
          role: "member",
        },
      ],
    },
    [`POST ${BASE}/sessions`]: { status: 201, body: group },
    [`GET ${BASE}/sessions/group-1/messages?limit=200`]: {
      body: [
        {
          id: "m1",
          session_id: "group-1",
          role: "user",
          parts: [{ type: "text", text: "大家好" }],
          created_at: "2026-01-01T00:00:00Z",
        },
      ],
    },
    [`GET ${BASE}/sessions/group-1/participants`]: {
      body: [
        {
          user_id: "user-1",
          email: "owner@example.invalid",
          display_name: "Owner",
          role: "owner",
        },
        {
          user_id: "user-2",
          email: "member@example.invalid",
          display_name: "Member",
          role: "member",
        },
      ],
    },
    [`GET ${BASE}/sessions/group-1/message-authors`]: {
      body: [{ message_id: "m1", user_id: "user-2" }],
    },
    [`GET ${BASE}/sessions/group-1/reads`]: {
      body: [
        {
          user_id: "user-2",
          last_read_message_id: "m1",
          read_at: "2026-01-01T00:01:00Z",
        },
      ],
    },
    [`POST ${BASE}/sessions/group-1/reads`]: {
      body: {
        user_id: "user-1",
        last_read_message_id: "m1",
        read_at: "2026-01-01T00:02:00Z",
      },
    },
  });

  await app.press("id:new-group-chat");
  await app.waitFor("id:group-chat-dialog");
  await app.clear("id:group-chat-title");
  await app.type("id:group-chat-title", "学习小组");
  await app.press("id:group-member-user-2");
  await app.press("id:group-chat-create");
  await app.waitUntil(() =>
    app
      .requests()
      .some((request) => request.method === "POST" && request.url === `${BASE}/sessions`),
  );
  const created = app
    .requests()
    .find((request) => request.method === "POST" && request.url === `${BASE}/sessions`);
  const body = JSON.parse(created?.body ?? "{}");
  expect(body.title).toBe("学习小组");
  expect(body.group_chat).toBe(true);
  expect(body.participant_user_ids).toEqual(["user-2"]);
  await app.waitFor("id:group-chat-badge");
  await app.waitFor("id:message-author-m1");
  expect(app.texts()).toContain("Member");
});

test("群聊普通消息走 messages 接口且不创建 run", async () => {
  const group = {
    id: "group-1",
    title: "学习小组",
    group_chat: true,
    created_at: "2026-01-01T00:00:00Z",
    updated_at: "2026-01-01T00:00:00Z",
  };
  const participants = [
    {
      user_id: "user-1",
      email: "owner@example.invalid",
      display_name: "Owner",
      role: "owner" as const,
    },
    {
      user_id: "user-2",
      email: "member@example.invalid",
      display_name: "Member",
      role: "member" as const,
    },
  ];
  const readMarks: string[] = [];
  const app = await openDesktop({
    [SESSIONS_URL]: { body: [group] },
    [`GET ${BASE}/sessions/group-1/messages?limit=200`]: {
      body: [
        {
          id: "m1",
          session_id: "group-1",
          role: "user",
          parts: [{ type: "text", text: "大家好" }],
          created_at: "2026-01-01T00:00:00Z",
        },
      ],
    },
    [`GET ${BASE}/sessions/group-1/participants`]: { body: participants },
    [`GET ${BASE}/sessions/group-1/message-authors`]: {
      body: [{ message_id: "m1", user_id: "user-2" }],
    },
    [`GET ${BASE}/sessions/group-1/reads`]: {
      body: [
        {
          user_id: "user-2",
          last_read_message_id: "m1",
          read_at: "2026-01-01T00:01:00Z",
        },
      ],
    },
    [`POST ${BASE}/sessions/group-1/reads`]: (request) => {
      const messageId = String(JSON.parse(request.body ?? "{}").message_id ?? "");
      readMarks.push(messageId);
      return {
        body: {
          user_id: "user-1",
          last_read_message_id: messageId,
          read_at: "2026-01-01T00:02:00Z",
        },
      };
    },
    [`POST ${BASE}/sessions/group-1/messages`]: {
      status: 201,
      body: {
        message: {
          id: "m2",
          session_id: "group-1",
          role: "user",
          parts: [{ type: "text", text: "大家好呀" }],
          created_at: "2026-01-01T00:03:00Z",
        },
        run: null,
      },
    },
  });

  await app.waitFor("id:group-chat-badge");
  await app.waitFor("text:已读 2/2");
  await app.type("id:message-input", "大家好呀");
  await app.press("id:send-message");

  await app.waitUntil(() =>
    app
      .requests()
      .some(
        (request) =>
          request.method === "POST" &&
          request.url === `${BASE}/sessions/group-1/messages`,
      ),
  );
  const sent = app
    .requests()
    .find(
      (request) =>
        request.method === "POST" &&
        request.url === `${BASE}/sessions/group-1/messages`,
    );
  expect(JSON.parse(sent?.body ?? "{}")).toEqual({
    input: { type: "text", text: "大家好呀" },
  });
  expect(
    app
      .requests()
      .some(
        (request) =>
          request.method === "POST" &&
          request.url === `${BASE}/sessions/group-1/runs`,
      ),
  ).toBe(false);

  await app.waitFor("text:大家好呀");
  await app.waitUntil(() => readMarks.includes("m2"));
  expect(readMarks).toContain("m1");
  await app.waitFor("text:已读 1/2");
  expect(app.shows("id:stop-run")).toBe(false);
});

test("群聊 @ChatGPT 消息进入 SSE 运行路径", async () => {
  const group = {
    id: "group-1",
    title: "学习小组",
    group_chat: true,
    created_at: "2026-01-01T00:00:00Z",
    updated_at: "2026-01-01T00:00:00Z",
  };
  let eventReads = 0;
  const app = await openDesktop({
    [SESSIONS_URL]: { body: [group] },
    [`GET ${BASE}/sessions/group-1/messages?limit=200`]: { body: [] },
    [`GET ${BASE}/sessions/group-1/participants`]: {
      body: [
        {
          user_id: "user-1",
          email: "owner@example.invalid",
          display_name: "Owner",
          role: "owner",
        },
        {
          user_id: "user-2",
          email: "member@example.invalid",
          display_name: "Member",
          role: "member",
        },
      ],
    },
    [`GET ${BASE}/sessions/group-1/message-authors`]: { body: [] },
    [`GET ${BASE}/sessions/group-1/reads`]: { body: [] },
    [`POST ${BASE}/sessions/group-1/messages`]: {
      status: 201,
      body: {
        message: null,
        run: { id: RUN_ID, session_id: "group-1", status: "queued" },
      },
    },
    [`GET ${BASE}/runs/${RUN_ID}/events?from_seq=0`]: () => {
      eventReads += 1;
      return {
        headers: { "content-type": "text/event-stream" },
        body: RUN_STARTED_FRAME,
        ...(eventReads === 1
          ? { parts: [{ body: RUN_COMPLETED_FRAME, delay: 450 }] }
          : {}),
      };
    },
  });

  await app.waitFor("id:group-chat-badge");
  await app.type("id:message-input", "@chatgpt summarize this");
  await app.press("id:send-message");
  await app.waitFor("id:stop-run");

  const sent = app
    .requests()
    .find(
      (request) =>
        request.method === "POST" &&
        request.url === `${BASE}/sessions/group-1/messages`,
    );
  expect(JSON.parse(sent?.body ?? "{}")).toEqual({
    input: { type: "text", text: "@chatgpt summarize this" },
  });
  expect(
    app
      .requests()
      .some(
        (request) =>
          request.method === "POST" &&
          request.url === `${BASE}/sessions/group-1/runs`,
      ),
  ).toBe(false);
  await app.waitUntil(() =>
    app
      .requests()
      .some(
        (request) =>
          request.method === "GET" &&
          request.url === `${BASE}/runs/${RUN_ID}/events?from_seq=0`,
      ),
  );
  await app.waitFor("id:voice-mode");
});

test("群聊普通消息发送失败后恢复草稿", async () => {
  const group = {
    id: "group-1",
    title: "学习小组",
    group_chat: true,
    created_at: "2026-01-01T00:00:00Z",
    updated_at: "2026-01-01T00:00:00Z",
  };
  const app = await openDesktop({
    [SESSIONS_URL]: { body: [group] },
    [`GET ${BASE}/sessions/group-1/messages?limit=200`]: { body: [] },
    [`GET ${BASE}/sessions/group-1/participants`]: { body: [] },
    [`GET ${BASE}/sessions/group-1/message-authors`]: { body: [] },
    [`GET ${BASE}/sessions/group-1/reads`]: { body: [] },
    [`POST ${BASE}/sessions/group-1/messages`]: {
      status: 500,
      body: { code: "internal_error", message: "send failed" },
    },
  });

  await app.waitFor("id:group-chat-badge");
  await app.type("id:message-input", "保留这段草稿");
  await app.press("id:send-message");
  await app.waitFor("id:dismiss-error");
  await app.waitUntil(() => app.value("id:message-input") === "保留这段草稿");
  expect(app.shows("id:stop-run")).toBe(false);
});

test("置顶后会话排到列表最前", async () => {
  const app = await openDesktop({
    [patchUrl(SESSION_BETA_ID)]: { body: { ...SESSION_BETA, pinned: true } },
  });

  await app.waitUntil(() => {
    const alpha = app.layout(`id:session-row-${SESSION_ALPHA_ID}`);
    const beta = app.layout(`id:session-row-${SESSION_BETA_ID}`);
    return alpha !== null && beta !== null && beta.y > alpha.y;
  });

  await app.press(`id:session-menu-${SESSION_BETA_ID}`);
  await app.press(`id:session-pin-${SESSION_BETA_ID}`);
  await app.waitUntil(() => {
    const alpha = app.layout(`id:session-row-${SESSION_ALPHA_ID}`);
    const beta = app.layout(`id:session-row-${SESSION_BETA_ID}`);
    return alpha !== null && beta !== null && beta.y < alpha.y;
  });

  const alpha = app.layout(`id:session-row-${SESSION_ALPHA_ID}`);
  const beta = app.layout(`id:session-row-${SESSION_BETA_ID}`);
  expect(alpha).toBeDefined();
  expect(beta).toBeDefined();
  expect(beta!.y).toBeLessThan(alpha!.y);

  const patch = app
    .requests()
    .find(
      (request) =>
        request.method === "PATCH" && request.url === `${BASE}/sessions/${SESSION_BETA_ID}`,
    );
  expect(JSON.parse(patch?.body ?? "{}")).toEqual({ pinned: true });
});

test("归档后会话从默认列表消失", async () => {
  const app = await openDesktop({
    [patchUrl(SESSION_BETA_ID)]: { body: { ...SESSION_BETA, archived: true } },
  });
  await app.waitFor(`id:session-row-${SESSION_BETA_ID}`);

  await app.press(`id:session-menu-${SESSION_BETA_ID}`);
  await app.press(`id:session-archive-${SESSION_BETA_ID}`);
  await app.waitFor(`id:session-row-${SESSION_BETA_ID}`, { state: "gone" });

  expect(app.shows(`id:session-row-${SESSION_ALPHA_ID}`)).toBe(true);
  const patch = app
    .requests()
    .find(
      (request) =>
        request.method === "PATCH" && request.url === `${BASE}/sessions/${SESSION_BETA_ID}`,
    );
  expect(JSON.parse(patch?.body ?? "{}")).toEqual({ archived: true });
});

test("单会话可移入项目并更新本地项目状态", async () => {
  const app = await openDesktop({
    [`POST ${BASE}/sessions/bulk`]: (request) => {
      const body = JSON.parse(request.body ?? "{}") as { action?: string };
      return { body: { action: body.action ?? "move", affected: 1 } };
    },
  });
  await app.press(`id:session-menu-${SESSION_ALPHA_ID}`);
  await app.waitFor(`id:session-move-${SESSION_ALPHA_ID}`);
  await app.press(`id:session-move-${SESSION_ALPHA_ID}`);
  await app.waitFor("id:session-move-dialog");
  expect(app.texts()).toContain("移动“已有会话”");

  await app.press("id:session-move-project-trigger");
  await app.press("text:研究项目");
  await app.press("id:session-move-confirm");
  await app.waitFor("id:session-move-dialog", { state: "gone" });
  await app.waitUntil(() =>
    app
      .requests()
      .some(
        (request) =>
          request.method === "POST" && request.url === `${BASE}/sessions/bulk`,
      ),
  );

  const move = app
    .requests()
    .find(
      (request) =>
        request.method === "POST" && request.url === `${BASE}/sessions/bulk`,
    );
  expect(JSON.parse(move?.body ?? "{}")).toEqual({
    action: "move",
    session_ids: [SESSION_ALPHA_ID],
    target_project_id: PROJECT_ID,
  });
  expect(
    app
      .requests()
      .some(
        (request) =>
          request.method === "PATCH" &&
          request.url === `${BASE}/sessions/${SESSION_ALPHA_ID}`,
      ),
  ).toBe(false);

  await app.press(`id:session-menu-${SESSION_ALPHA_ID}`);
  await app.press(`id:session-move-${SESSION_ALPHA_ID}`);
  await app.waitFor("id:session-move-dialog");
  expect(app.texts()).toContain("研究项目");
  await app.press("id:session-move-cancel");
});

test("移出项目发送空目标并从当前项目视图移除", async () => {
  const alphaInProject = { ...SESSION_ALPHA, project_id: PROJECT_ID };
  const sessions = [alphaInProject, SESSION_BETA];
  const app = await openDesktop({
    [SESSIONS_URL]: { body: sessions },
    [`GET ${BASE}/sessions?project_id=${PROJECT_ID}`]: { body: sessions },
    [`POST ${BASE}/sessions/bulk`]: { body: { action: "move", affected: 1 } },
  });
  await app.waitFor(`id:session-row-${SESSION_ALPHA_ID}`);
  await app.press("id:project-trigger");
  await app.press("text:研究项目");
  await app.waitUntil(() =>
    app
      .requests()
      .some((request) => request.url === `${BASE}/sessions?project_id=${PROJECT_ID}`),
  );

  await app.press(`id:session-menu-${SESSION_ALPHA_ID}`);
  await app.press(`id:session-move-${SESSION_ALPHA_ID}`);
  await app.waitFor("id:session-move-dialog");
  expect(app.texts()).toContain("研究项目");
  await app.press("id:session-move-project-trigger");
  await app.press("text:无项目");
  await app.press("id:session-move-confirm");
  await app.waitFor("id:session-move-dialog", { state: "gone" });
  await app.waitUntil(() =>
    app
      .requests()
      .some(
        (request) =>
          request.method === "POST" && request.url === `${BASE}/sessions/bulk`,
      ),
  );

  const move = app
    .requests()
    .find(
      (request) =>
        request.method === "POST" && request.url === `${BASE}/sessions/bulk`,
    );
  expect(JSON.parse(move?.body ?? "{}")).toEqual({
    action: "move",
    session_ids: [SESSION_ALPHA_ID],
    target_project_id: null,
  });
  await app.waitFor(`id:session-row-${SESSION_ALPHA_ID}`, { state: "gone" });
  expect(app.shows(`id:session-row-${SESSION_BETA_ID}`)).toBe(true);
  expect(app.shows(`id:session-title-${SESSION_BETA_ID}`)).toBe(true);
});

test("批量选择会话移动并排除临时会话", async () => {
  const temporary = {
    id: "00000000-0000-0000-0000-0000000000b9",
    title: "临时会话",
    temporary: true,
    project_id: null,
    created_at: "2023-11-14T22:13:20Z",
    updated_at: "2023-11-14T22:13:20Z",
  };
  const app = await openDesktop({
    [SESSIONS_URL]: { body: [SESSION_ALPHA, SESSION_BETA, temporary] },
    [`POST ${BASE}/sessions/bulk`]: { body: { action: "move", affected: 2 } },
  });
  await app.waitFor(`id:session-row-${SESSION_ALPHA_ID}`);
  expect(app.shows(`id:session-move-${temporary.id}`)).toBe(false);

  await app.press("id:session-batch-toggle");
  await app.waitFor("id:session-batch-toolbar");
  expect(app.texts()).toContain("已选 0");
  await app.press(`id:session-batch-checkbox-${SESSION_ALPHA_ID}`);
  await app.press(`id:session-batch-checkbox-${SESSION_BETA_ID}`);
  await app.waitFor("text:已选 2");
  await app.press("id:session-batch-move");
  await app.waitFor("id:session-move-dialog");
  expect(app.texts()).toContain("移动 2 个会话");

  await app.press("id:session-move-project-trigger");
  await app.press("text:研究项目");
  await app.press("id:session-move-confirm");
  await app.waitFor("id:session-move-dialog", { state: "gone" });
  await app.waitUntil(() =>
    app
      .requests()
      .some(
        (request) =>
          request.method === "POST" && request.url === `${BASE}/sessions/bulk`,
      ),
  );

  const move = app
    .requests()
    .find(
      (request) =>
        request.method === "POST" && request.url === `${BASE}/sessions/bulk`,
    );
  expect(JSON.parse(move?.body ?? "{}")).toEqual({
    action: "move",
    session_ids: [SESSION_ALPHA_ID, SESSION_BETA_ID],
    target_project_id: PROJECT_ID,
  });
  expect(
    app
      .requests()
      .some((request) => request.method === "PATCH" && request.url.includes("/sessions/")),
  ).toBe(false);
  await app.waitFor("id:session-batch-toolbar", { state: "gone" });

  await app.press(`id:session-menu-${SESSION_ALPHA_ID}`);
  await app.press(`id:session-move-${SESSION_ALPHA_ID}`);
  await app.waitFor("id:session-move-dialog");
  expect(app.texts()).toContain("研究项目");
  await app.press("id:session-move-cancel");
});

test("搜索输入调用 /sessions/search 并替换列表", async () => {
  const app = await openDesktop({
    [SEARCH_URL]: (request) => {
      const query = decodeURIComponent(request.url.split("q=")[1] ?? "");
      return { body: query === "beta" ? [SESSION_BETA] : [] };
    },
  });
  await app.waitFor(`id:session-row-${SESSION_ALPHA_ID}`);

  await app.type("id:session-search", "beta");
  await app.waitFor(`id:session-row-${SESSION_BETA_ID}`);
  await app.waitFor(`id:session-row-${SESSION_ALPHA_ID}`, { state: "gone" });

  const searchRequests = app
    .requests()
    .filter((request) => request.url.startsWith(`${BASE}/sessions/search?q=`));
  expect(searchRequests.some((request) => request.url === `${BASE}/sessions/search?q=beta`)).toBe(
    true,
  );

  await app.clear("id:session-search");
  await app.waitFor(`id:session-row-${SESSION_ALPHA_ID}`);
});

test("搜索带上当前项目的 project_id", async () => {
  const app = await openDesktop({
    [`GET ${BASE}/sessions?project_id=${PROJECT_ID}`]: { body: [SESSION_BETA] },
    [SEARCH_URL]: (request) => {
      const query = decodeURIComponent(request.url.split("q=")[1] ?? "");
      return { body: query.startsWith("alpha") ? [SESSION_ALPHA] : [] };
    },
  });
  await app.waitFor(`id:session-row-${SESSION_ALPHA_ID}`);

  await app.press("id:project-trigger");
  await app.press("text:研究项目");
  await app.waitUntil(() =>
    app
      .requests()
      .some((request) => request.url === `${BASE}/sessions?project_id=${PROJECT_ID}`),
  );

  await app.type("id:session-search", "alpha");
  await app.waitUntil(() =>
    app
      .requests()
      .some(
        (request) =>
          request.url === `${BASE}/sessions/search?q=alpha&project_id=${PROJECT_ID}`,
      ),
  );
});

test("项目可以编辑并二次确认删除", async () => {
  const app = await openDesktop({
    [`GET ${BASE}/sessions?project_id=${PROJECT_ID}`]: { body: [SESSION_ALPHA] },
    [`PATCH ${BASE}/projects/${PROJECT_ID}`]: (request) => {
      const body = JSON.parse(request.body ?? "{}") as {
        name?: string;
        instructions?: string;
      };
      return { body: { ...PROJECT_ALPHA, ...body } };
    },
    [`DELETE ${BASE}/projects/${PROJECT_ID}`]: { status: 204 },
  });
  await app.waitFor("id:project-trigger");
  await app.press("id:project-trigger");
  await app.press("text:研究项目");
  await app.waitFor("id:edit-project");

  await app.press("id:edit-project");
  await app.waitFor("id:project-dialog");
  await app.clear("id:project-name-input");
  await app.type("id:project-name-input", "改名项目");
  await app.clear("id:project-instructions-input");
  await app.type("id:project-instructions-input", "新指令");
  await app.press("id:project-save");
  await app.waitFor("text:改名项目");

  const patch = app
    .requests()
    .find(
      (request) =>
        request.method === "PATCH" && request.url === `${BASE}/projects/${PROJECT_ID}`,
    );
  expect(JSON.parse(patch?.body ?? "{}")).toEqual({
    name: "改名项目",
    instructions: "新指令",
    visibility: "space",
  });

  await app.press("id:edit-project");
  await app.waitFor("id:project-delete");
  app.onDialog(() => "删除");
  await app.press("id:project-delete");
  await app.waitUntil(() =>
    app
      .requests()
      .some(
        (request) =>
          request.method === "DELETE" && request.url === `${BASE}/projects/${PROJECT_ID}`,
      ),
  );
  await app.waitFor("text:全部项目");
});

test("可以生成、复制并撤销项目分享链接", async () => {
  const shareId = "00000000-0000-0000-0000-0000000002a1";
  const token = "c".repeat(64);
  let shares: Array<{
    id: string;
    project_id: string;
    created_at: string;
    revoked_at?: string | null;
  }> = [];
  const app = await openDesktop({
    [`GET ${BASE}/sessions?project_id=${PROJECT_ID}`]: { body: [SESSION_ALPHA] },
    [`GET ${BASE}/projects/${PROJECT_ID}/shares`]: () => ({ body: shares }),
    [`POST ${BASE}/projects/${PROJECT_ID}/shares`]: () => {
      const share = {
        id: shareId,
        project_id: PROJECT_ID,
        created_at: "2023-11-14T22:13:20Z",
      };
      shares = [share];
      return {
        status: 201,
        body: { share, token, path: `/project-shares/${token}` },
      };
    },
    [`DELETE ${BASE}/project-shares/${shareId}`]: () => {
      shares = shares.map((share) => ({
        ...share,
        revoked_at: "2023-11-14T22:14:20Z",
      }));
      return { body: shares[0] };
    },
  });

  await app.waitFor("id:project-trigger");
  await app.press("id:project-trigger");
  await app.press("text:研究项目");
  await app.waitFor("id:edit-project");
  await app.press("id:edit-project");
  await app.waitFor("id:project-share");
  await app.press("id:project-share");
  await app.waitFor("id:project-share-dialog");
  await app.press("id:project-share-create");
  await app.waitFor("id:project-share-link");
  expect(app.texts()).toContain(`${BASE}/project-shares/${token}`);
  await app.press("id:project-share-copy");
  expect(app.clipboardItem()?.text).toBe(`${BASE}/project-shares/${token}`);
  app.onDialog(() => "撤销");
  await app.press(`id:project-share-revoke-${shareId}`);
  await app.waitFor("text:链接已撤销");
});

test("可以通过项目分享链接导入模板", async () => {
  const token = "d".repeat(64);
  const imported = {
    ...PROJECT_ALPHA,
    id: "00000000-0000-0000-0000-0000000002a2",
    name: "导入的研究项目",
  };
  const app = await openDesktop({
    [`POST ${BASE}/project-shares/${token}/import`]: {
      status: 201,
      body: imported,
    },
    [`GET ${BASE}/sessions?project_id=${imported.id}`]: { body: [] },
  });

  await app.press("id:import-share");
  await app.waitFor("id:import-share-dialog");
  await app.type("id:import-share-input", `${BASE}/project-shares/${token}`);
  await app.press("id:import-share-confirm");
  await app.waitFor("text:导入的研究项目");
  expect(
    app
      .requests()
      .some(
        (request) =>
          request.method === "POST" &&
          request.url === `${BASE}/project-shares/${token}/import`,
      ),
  ).toBe(true);
});

test("可以创建私有项目并管理协作者权限", async () => {
  const ownerId = "00000000-0000-0000-0000-0000000000e0";
  const memberId = "00000000-0000-0000-0000-0000000002c2";
  const privateProjectId = "00000000-0000-0000-0000-0000000002c1";
  const owner = {
    user_id: ownerId,
    email: "owner@example.invalid",
    display_name: "Owner",
    role: "owner" as const,
    created_at: "2023-11-14T22:13:20Z",
  };
  const collaborator = {
    user_id: memberId,
    email: "member@example.invalid",
    display_name: "Member Two",
    role: "member" as const,
    created_at: "2023-11-14T22:13:20Z",
  };
  let members: ProjectMember[] = [owner];
  const privateProject = {
    ...PROJECT_ALPHA,
    id: privateProjectId,
    name: "私有研究",
    instructions: "仅团队可见",
    visibility: "private" as const,
    created_by_user_id: ownerId,
    role: "owner" as const,
  };
  const app = await openDesktop({
    [`GET ${BASE}/members`]: { body: [owner, collaborator] },
    [`POST ${BASE}/projects`]: (request) => {
      const body = JSON.parse(request.body ?? "{}") as {
        name?: string;
        instructions?: string;
        visibility?: "space" | "private";
      };
      return {
        status: 201,
        body: {
          ...privateProject,
          name: body.name ?? privateProject.name,
          instructions: body.instructions ?? privateProject.instructions,
          visibility: body.visibility ?? "space",
        },
      };
    },
    [`GET ${BASE}/sessions?project_id=${privateProjectId}`]: { body: [] },
    [`GET ${BASE}/projects/${privateProjectId}/members`]: () => ({ body: members }),
    [`PUT ${BASE}/projects/${privateProjectId}/members/${memberId}`]: (request) => {
      const body = JSON.parse(request.body ?? "{}") as {
        role?: "editor" | "viewer";
      };
      const updated = {
        user_id: memberId,
        email: collaborator.email,
        display_name: collaborator.display_name,
        role: body.role ?? "editor",
        created_at: collaborator.created_at,
      };
      members = [
        ...members.filter((member) => member.user_id !== memberId),
        updated,
      ];
      return { body: updated };
    },
    [`DELETE ${BASE}/projects/${privateProjectId}/members/${memberId}`]: () => {
      members = members.filter((member) => member.user_id !== memberId);
      return { status: 204 };
    },
  });

  await app.press("id:new-project");
  await app.waitFor("id:project-dialog");
  await app.type("id:project-name-input", "私有研究");
  await app.type("id:project-instructions-input", "仅团队可见");
  await app.press("id:project-visibility-select");
  await app.waitFor("text:仅协作者可见");
  await app.press("text:仅协作者可见");
  await app.press("id:project-create");
  await app.waitFor("text:私有研究");

  const create = app
    .requests()
    .find(
      (request) =>
        request.method === "POST" && request.url === `${BASE}/projects`,
    );
  expect(JSON.parse(create?.body ?? "{}")).toEqual({
    name: "私有研究",
    instructions: "仅团队可见",
    visibility: "private",
  });

  await app.press("id:edit-project");
  await app.waitFor("id:project-members");
  await app.press("id:project-members");
  await app.waitFor("id:project-members-dialog");
  await app.waitFor(`id:project-member-add-${memberId}`);
  await app.press(`id:project-member-add-${memberId}`);
  await app.waitFor(`id:project-member-role-${memberId}`);

  await app.press(`id:project-member-role-${memberId}`);
  await app.waitFor("text:只读");
  await app.press("text:只读");
  await app.waitUntil(() =>
    app
      .requests()
      .some(
        (request) =>
          request.method === "PUT" &&
          request.url === `${BASE}/projects/${privateProjectId}/members/${memberId}` &&
          JSON.parse(request.body ?? "{}").role === "viewer",
      ),
  );

  app.onDialog(() => "移除");
  await app.press(`id:project-member-remove-${memberId}`);
  await app.waitUntil(() =>
    app
      .requests()
      .some(
        (request) =>
          request.method === "DELETE" &&
          request.url === `${BASE}/projects/${privateProjectId}/members/${memberId}`,
      ),
  );
});

test("模型选择器按 provider 分组并记住选择", async () => {
  const app = await openDesktop();
  await app.waitFor("id:model-trigger");

  await app.press("id:model-trigger");
  await app.waitFor("text:openai");
  await app.waitFor("text:anthropic");
  await app.waitFor("text:Gemini 2.5 Pro");

  const texts = app.texts();
  expect(texts).toContain("openai");
  expect(texts).toContain("anthropic");
  expect(texts).toContain("gemini");
  expect(texts).toContain("GPT-4o");
  expect(texts).toContain("Claude Sonnet 4.5");

  await app.press("text:Claude Sonnet 4.5");
  await app.waitFor("id:reasoning-option-high");
  expect(app.texts().some((text) => text.includes("Claude Sonnet 4.5"))).toBe(true);
  expect(app.texts()).toContain("默认");
  await app.waitUntil(() => app.storage()["ui.model"] === "anthropic:claude-sonnet-4-5");
  expect(app.storage()["ui.model"]).toBe("anthropic:claude-sonnet-4-5");
});

test("未显式选择模型时采用工作区默认模型", async () => {
  const runUrl = `${BASE}/sessions/${SESSION_ALPHA_ID}/runs`;
  const app = await openDesktop({
    [CREATE_RUN_URL]: {
      status: 201,
      body: { id: "run-workspace-default", status: "queued" },
    },
    [`GET ${BASE}/space/settings`]: {
      body: {
        allowed_models: [],
        default_model: "anthropic:claude-sonnet-4-5",
        workspace_instructions: "",
      },
    },
  });
  await app.waitFor("id:model-trigger");
  await app.waitFor("text:Claude Sonnet 4.5");
  expect(app.storage()["ui.model"]).toBeUndefined();
  await app.type("id:message-input", "hello");
  await app.press("id:send-message");
  await app.waitUntil(() =>
    app
      .requests()
      .some(
        (request) =>
          request.method === "POST" && request.url === runUrl,
      ),
  );
  const request = app
    .requests()
    .find(
      (item) => item.method === "POST" && item.url === runUrl,
    );
  expect(JSON.parse(request?.body ?? "{}").model).toBeUndefined();
});

test("创建 run 时发送选中的模型", async () => {
  const runUrl = `${BASE}/sessions/${SESSION_ALPHA_ID}/runs`;
  const app = await openDesktop({
    [CREATE_RUN_URL]: { status: 201, body: { id: "run-model", status: "queued" } },
  });
  await app.waitFor("id:model-trigger");
  await app.press("id:model-trigger");
  await app.press("text:Claude Sonnet 4.5");
  await app.press("id:model-config-close");
  await app.type("id:message-input", "hello");
  await app.press("id:send-message");
  await app.waitUntil(() =>
    app.requests().some((request) => request.method === "POST" && request.url === runUrl),
  );
  const request = app
    .requests()
    .find((item) => item.method === "POST" && item.url === runUrl);
  expect(JSON.parse(request?.body ?? "{}")).toEqual({
    input: { type: "text", text: "hello" },
    model: "anthropic:claude-sonnet-4-5",
  });
});

test("工具权限模式选择会随 run 发送", async () => {
  const runUrl = `${BASE}/sessions/${SESSION_ALPHA_ID}/runs`;
  const app = await openDesktop({
    [CREATE_RUN_URL]: { status: 201, body: { id: "run-permission", status: "queued" } },
  });
  await app.waitFor("id:permission-trigger");
  expect(app.texts()).toContain("请求批准");
  await app.press("id:permission-trigger");
  await app.press("text:帮我批准");
  await app.waitUntil(() => app.storage()["ui.permission_mode"] === "approve_for_me");
  expect(app.storage()["ui.permission_mode"]).toBe("approve_for_me");

  await app.type("id:message-input", "run the tool");
  await app.press("id:send-message");
  await app.waitUntil(() =>
    app.requests().some((request) => request.method === "POST" && request.url === runUrl),
  );
  const request = app
    .requests()
    .find((item) => item.method === "POST" && item.url === runUrl);
  expect(JSON.parse(request?.body ?? "{}").permission_mode).toBe("approve_for_me");
});

test("选择自定义助手和推理强度并随 run 发送", async () => {
  const AGENT_ID = "00000000-0000-0000-0000-0000000009a1";
  const app = await openDesktop({
    [`GET ${BASE}/agents`]: {
      body: [
        {
          id: AGENT_ID,
          name: "Deep Researcher",
          description: "Research with citations",
          system_prompt: "Research with citations",
          model: "claude-sonnet-4-5",
          tools: ["deep_research", "web_search"],
          skills: [],
          budget: { max_steps: 24 },
          conversation_starters: ["Summarize the latest report"],
          knowledge_collection_ids: [],
          version: 1,
          enabled: true,
        },
      ],
    },
    [CREATE_RUN_URL]: { status: 201, body: { id: RUN_ID, status: "queued" } },
    [`GET ${BASE}/runs/${RUN_ID}/events?from_seq=0`]: {
      headers: { "content-type": "text/event-stream" },
      body: RUN_STARTED_FRAME + RUN_COMPLETED_FRAME,
    },
  });

  await app.type("id:message-input", "@Deep");
  await app.waitFor(`id:composer-context-option-agent-${AGENT_ID}`);
  await app.press(`id:composer-context-option-agent-${AGENT_ID}`);
  await app.waitUntil(() => app.storage()["ui.agent"] === AGENT_ID);
  expect(app.storage()["ui.model"]).toBe("anthropic:claude-sonnet-4-5");

  await app.waitFor("id:model-trigger");
  await app.press("id:model-trigger");
  await app.waitFor("id:model-config-panel");
  await app.press("id:reasoning-option-high");
  await app.waitUntil(() => app.storage()["ui.reasoning_effort"] === "high");
  await app.press("id:model-config-close");

  await app.type("id:message-input", "compare async runtimes");
  await app.press("id:send-message");
  await app.waitUntil(() =>
    app.requests().some((item) => `${item.method} ${item.url}` === CREATE_RUN_URL),
  );
  const request = app
    .requests()
    .find((item) => `${item.method} ${item.url}` === CREATE_RUN_URL);
  const body = JSON.parse(request?.body ?? "{}");
  expect(body.agent_id).toBe(AGENT_ID);
  expect(body.reasoning_effort).toBe("high");
  expect(body.model).toBe("anthropic:claude-sonnet-4-5");
});

test("选择 Agent 后可以从对话开场白直接发送", async () => {
  const AGENT_ID = "00000000-0000-0000-0000-0000000009b1";
  const app = await openDesktop({
    [`GET ${BASE}/agents`]: {
      body: [
        {
          id: AGENT_ID,
          name: "Research Coach",
          description: "Helps structure research questions",
          system_prompt: "Be rigorous",
          model: "claude-sonnet-4-5",
          tools: [],
          skills: [],
          budget: {},
          conversation_starters: ["Summarize the latest report"],
          knowledge_collection_ids: [],
          version: 1,
          enabled: true,
        },
      ],
    },
    [CREATE_RUN_URL]: { status: 201, body: { id: RUN_ID, status: "queued" } },
    [`GET ${BASE}/runs/${RUN_ID}/events?from_seq=0`]: {
      headers: { "content-type": "text/event-stream" },
      body: RUN_STARTED_FRAME + RUN_COMPLETED_FRAME,
    },
  });

  await app.type("id:message-input", "@Research");
  await app.waitFor(`id:composer-context-option-agent-${AGENT_ID}`);
  await app.press(`id:composer-context-option-agent-${AGENT_ID}`);
  await app.waitFor("text:Summarize the latest report");
  await app.press("text:Summarize the latest report");
  await app.waitUntil(() =>
    app.requests().some((item) => `${item.method} ${item.url}` === CREATE_RUN_URL),
  );
  const request = app
    .requests()
    .find((item) => `${item.method} ${item.url}` === CREATE_RUN_URL);
  const body = JSON.parse(request?.body ?? "{}");
  expect(body.input.text).toBe("Summarize the latest report");
  expect(body.model).toBe("anthropic:claude-sonnet-4-5");
  expect(body.agent_id).toBe(AGENT_ID);
});

test("429 quota_exceeded 在 UI 上显示为错误条", async () => {
  const app = await openDesktop({
    [CREATE_RUN_URL]: { status: 429, body: QUOTA_EXCEEDED_BODY },
  });
  await app.waitFor(`id:session-title-${SESSION_ALPHA_ID}`);

  await app.type("id:message-input", "hi");
  await app.press("id:send-message");

  await app.waitFor("id:dismiss-error");
  await app.waitFor("text:/quota_exceeded/");
  expect(app.texts().some((text) => text.includes("配额已用完（quota_exceeded）"))).toBe(true);
  expect(app.shows("id:stop-run")).toBe(false);

  await app.press("id:dismiss-error");
  await app.waitFor("id:dismiss-error", { state: "gone" });
});
