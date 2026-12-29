import { expect, open, test } from "nsh/test";
import type { StubRequest, StubResponse } from "nsh/test";

import {
  COLLECTION_HANDBOOK,
  COLLECTION_ID,
  COLLECTION_ID_SECOND,
  COLLECTION_RUNBOOKS,
  DOCUMENT_FAILED,
  DOCUMENT_ID,
  DOCUMENT_ID_FAILED,
  DOCUMENT_ID_READY,
  DOCUMENT_PENDING,
  DOCUMENT_READY,
  SEARCH_HITS,
  SEARCH_HIT_HANDBOOK,
  UNSUPPORTED_MIME_BODY,
} from "./src/knowledge-fixtures";
import {
  MODELS,
  PROJECT_ALPHA,
  SESSION_ALPHA,
  USAGE_SUMMARY,
} from "./src/api-fixtures";
import {
  RUN_COMPLETED_FRAME,
  RUN_ID,
  RUN_STARTED_FRAME,
} from "./src/gateway-frames";
import type { Collection, Document } from "./src/api";

const BASE = "https://api.lanting.example";
const TEMP_SESSION_ID = "00000000-0000-0000-0000-0000000000f1";

type Routes = Record<
  string,
  StubResponse | ((request: StubRequest) => StubResponse | Promise<StubResponse>)
>;

function baseRoutes(overrides: Routes = {}): Routes {
  return {
    [`GET ${BASE}/sessions`]: { body: [SESSION_ALPHA] },
    [`GET ${BASE}/projects`]: { body: [PROJECT_ALPHA] },
    [`GET ${BASE}/models`]: { body: MODELS },
    [`GET ${BASE}/usage`]: { body: USAGE_SUMMARY },
    [`GET ${BASE}/collections`]: { body: [COLLECTION_HANDBOOK] },
    [`GET ${BASE}/files?limit=200`]: { body: [] },
    [`GET ${BASE}/documents`]: { body: [DOCUMENT_READY] },
    ...overrides,
  };
}

async function openKnowledge(overrides: Routes = {}) {
  const app = await open("./App.tsx", {
    width: 1280,
    height: 800,
    platform: "macos",
    storage: { "auth.token": "test-token" },
    network: baseRoutes(overrides),
  });
  await app.press("id:settings-button");
  await app.waitFor("id:settings-tab-knowledge");
  await app.press("id:settings-tab-knowledge");
  await app.waitFor("id:knowledge-panel");
  return app;
}

test("新建集合后列表刷新", async () => {
  const collections: Collection[] = [COLLECTION_HANDBOOK];
  const app = await openKnowledge({
    [`GET ${BASE}/collections`]: () => ({ body: collections }),
    [`POST ${BASE}/collections`]: (request) => {
      const body = JSON.parse(request.body ?? "{}") as { name?: string };
      const created: Collection = {
        ...COLLECTION_RUNBOOKS,
        name: body.name ?? "",
      };
      collections.push(created);
      return { status: 201, body: created };
    },
  });
  await app.waitFor(`id:collection-row-${COLLECTION_ID}`);

  await app.type("id:collection-name-input", "Runbooks");
  await app.press("id:collection-create");
  await app.waitFor(`id:collection-row-${COLLECTION_ID_SECOND}`);
  expect(app.texts()).toContain("Runbooks");

  const listRequests = app
    .requests()
    .filter((request) => request.method === "GET" && request.url === `${BASE}/collections`);
  expect(listRequests.length).toBeGreaterThanOrEqual(2);
  const post = app
    .requests()
    .find((request) => request.method === "POST" && request.url === `${BASE}/collections`);
  expect(JSON.parse(post?.body ?? "{}")).toEqual({ name: "Runbooks" });
});

test("重命名集合后列表更新", async () => {
  const app = await openKnowledge({
    [`PATCH ${BASE}/collections/${COLLECTION_ID}`]: (request) => {
      const body = JSON.parse(request.body ?? "{}") as { name?: string };
      return { body: { ...COLLECTION_HANDBOOK, name: body.name ?? "" } };
    },
  });
  await app.waitFor(`id:collection-row-${COLLECTION_ID}`);

  await app.press(`id:collection-rename-${COLLECTION_ID}`);
  await app.waitFor("id:collection-rename-input");
  await app.clear("id:collection-rename-input");
  await app.type("id:collection-rename-input", "新手册");
  await app.press("id:collection-rename-save");
  await app.waitFor("text:新手册");

  const patch = app
    .requests()
    .find(
      (request) =>
        request.method === "PATCH" &&
        request.url === `${BASE}/collections/${COLLECTION_ID}`,
    );
  expect(JSON.parse(patch?.body ?? "{}")).toEqual({ name: "新手册" });
});

test("上传文档后出现且状态徽标正确", async () => {
  const documents: Document[] = [];
  const app = await openKnowledge({
    [`GET ${BASE}/documents`]: () => ({ body: documents }),
    [`POST ${BASE}/documents`]: (request) => {
      const body = JSON.parse(request.body ?? "{}") as {
        name?: string;
        mime?: string;
        content?: string;
      };
      const created: Document = {
        ...DOCUMENT_PENDING,
        name: body.name ?? "",
        mime: body.mime ?? "text/markdown",
        byte_size: (body.content ?? "").length,
      };
      documents.push(created);
      return { status: 201, body: created };
    },
  });
  await app.waitFor("id:document-upload");

  await app.type("id:document-name-input", "handbook.md");
  await app.type("id:document-content-input", "hello knowledge");
  await app.press("id:document-upload");
  await app.waitFor(`id:document-row-${DOCUMENT_ID}`);
  await app.waitFor(`id:document-status-${DOCUMENT_ID}`);
  expect(app.texts()).toContain("pending");
  expect(app.texts().some((text) => text.includes("text/markdown"))).toBe(true);

  const post = app
    .requests()
    .find((request) => request.method === "POST" && request.url === `${BASE}/documents`);
  expect(JSON.parse(post?.body ?? "{}")).toEqual({
    name: "handbook.md",
    mime: "text/markdown",
    content: "hello knowledge",
  });
  const listRequests = app
    .requests()
    .filter((request) => request.method === "GET" && request.url === `${BASE}/documents`);
  expect(listRequests.length).toBeGreaterThanOrEqual(2);
});

test("failed 文档显示错误摘要", async () => {
  const app = await openKnowledge({
    [`GET ${BASE}/documents`]: { body: [DOCUMENT_FAILED] },
  });
  await app.waitFor(`id:document-row-${DOCUMENT_ID_FAILED}`);
  await app.waitFor(`id:document-error-${DOCUMENT_ID_FAILED}`);

  expect(app.texts()).toContain("failed");
  expect(
    app
      .texts()
      .some((text) => text.includes("embedding failed: provider returned 500")),
  ).toBe(true);
});

test("检索命中列表渲染并格式化 score", async () => {
  const app = await openKnowledge({
    [`GET ${BASE}/knowledge/search?q=*`]: { body: SEARCH_HITS },
  });
  await app.waitFor("id:kb-search-input");

  await app.type("id:kb-search-input", "postgres");
  await app.press("id:kb-search-button");
  await app.waitFor(`id:kb-hit-${SEARCH_HIT_HANDBOOK.chunk_id}`);

  const texts = app.texts();
  expect(texts).toContain("handbook.md");
  expect(texts).toContain("runbook.txt");
  expect(texts).toContain("0.50");
  expect(texts).toContain("0.33");
  expect(texts).toContain("lanting keeps run events in postgres");
  expect(texts.some((text) => text.includes("偏移 128"))).toBe(true);

  const request = app
    .requests()
    .find(
      (item) =>
        item.method === "GET" &&
        item.url === `${BASE}/knowledge/search?q=postgres&top_k=10`,
    );
  expect(request).toBeDefined();
});

test("unsupported_mime 的 400 在 UI 上显示为错误条", async () => {
  const app = await openKnowledge({
    [`POST ${BASE}/documents`]: { status: 400, body: UNSUPPORTED_MIME_BODY },
  });
  await app.waitFor("id:document-upload");

  await app.type("id:document-name-input", "report.pdf");
  await app.type("id:document-content-input", "placeholder");
  await app.press("id:document-upload");
  await app.waitFor("id:knowledge-error");

  expect(
    app.texts().some((text) => text.includes("unsupported_mime")),
  ).toBe(true);
  expect(app.shows(`id:document-row-${DOCUMENT_ID_READY}`)).toBe(true);
});

test("选择项目后按项目过滤集合、创建项目集合并在检索时带上 project_id", async () => {
  const projectId = PROJECT_ALPHA.id;
  const projectCollection: Collection = {
    ...COLLECTION_RUNBOOKS,
    project_id: projectId,
  };
  const app = await openKnowledge({
    [`GET ${BASE}/collections?project_id=${projectId}`]: {
      body: [projectCollection],
    },
    [`GET ${BASE}/documents?project_id=${projectId}`]: { body: [] },
    [`POST ${BASE}/collections`]: (request) => {
      const body = JSON.parse(request.body ?? "{}") as {
        name?: string;
        project_id?: string;
      };
      return {
        status: 201,
        body: {
          id: "00000000-0000-0000-0000-0000000000d9",
          name: body.name ?? "",
          project_id: body.project_id ?? null,
          created_at: "2023-11-14T22:13:20Z",
        },
      };
    },
    [`GET ${BASE}/knowledge/search?q=async&project_id=${projectId}&top_k=10`]: {
      body: [],
    },
  });
  await app.waitFor("id:knowledge-project-trigger");
  await app.press("id:knowledge-project-trigger");
  await app.waitFor("text:研究项目");
  await app.press("text:研究项目");
  await app.waitUntil(() =>
    app
      .requests()
      .some(
        (request) =>
          request.method === "GET" &&
          request.url === `${BASE}/collections?project_id=${projectId}`,
      ),
  );
  await app.waitFor(`id:collection-row-${COLLECTION_ID_SECOND}`);

  await app.type("id:collection-name-input", "项目文件");
  await app.press("id:collection-create");
  await app.waitUntil(() =>
    app
      .requests()
      .some(
        (request) =>
          request.method === "POST" &&
          request.url === `${BASE}/collections` &&
          JSON.parse(request.body ?? "{}").project_id === projectId,
      ),
  );

  await app.type("id:kb-search-input", "async");
  await app.press("id:kb-search-button");
  await app.waitUntil(() =>
    app
      .requests()
      .some(
        (request) =>
          request.method === "GET" &&
          request.url ===
            `${BASE}/knowledge/search?q=async&project_id=${projectId}&top_k=10`,
      ),
  );
});

test("对话页通过 @ 知识选择集合并随 run 发送 knowledge_collection_ids", async () => {
  const runBodies: Record<string, unknown>[] = [];
  const app = await open("./App.tsx", {
    width: 1280,
    height: 800,
    platform: "macos",
    storage: { "auth.token": "test-token" },
    network: baseRoutes({
      [`POST ${BASE}/sessions`]: {
        status: 201,
        body: {
          id: TEMP_SESSION_ID,
          title: "",
          pinned: false,
          temporary: true,
          project_id: null,
        },
      },
      [`GET ${BASE}/sessions/${TEMP_SESSION_ID}/messages?limit=200`]: {
        body: [],
      },
      [`GET ${BASE}/sessions/${TEMP_SESSION_ID}/feedback`]: { body: [] },
      [`POST ${BASE}/sessions/${TEMP_SESSION_ID}/runs`]: (request) => {
        runBodies.push(JSON.parse(request.body ?? "{}"));
        return {
          status: 201,
          body: {
            id: RUN_ID,
            session_id: TEMP_SESSION_ID,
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

  await app.press("id:new-temporary-session");
  await app.waitFor(`id:session-title-${TEMP_SESSION_ID}`);
  await app.type("id:message-input", "@知识");
  await app.waitFor("id:composer-context-menu");
  await app.waitFor(`id:composer-context-option-knowledge-${COLLECTION_ID}`);
  await app.press(`id:composer-context-option-knowledge-${COLLECTION_ID}`);
  await app.waitFor(`id:composer-context-chip-knowledge-${COLLECTION_ID}`);
  expect(app.value("id:message-input")).toBe("");

  await app.type("id:message-input", "summarize handbook");
  await app.press("id:send-message");
  await app.waitUntil(() => runBodies.length === 1);
  expect(runBodies[0]?.knowledge_collection_ids).toEqual([COLLECTION_ID]);
});

test("选中集合过滤文档，删除文档需二次确认", async () => {
  const filtered: Document[] = [DOCUMENT_PENDING];
  const app = await openKnowledge({
    [`GET ${BASE}/documents?collection_id=${COLLECTION_ID}`]: () => ({ body: filtered }),
    [`DELETE ${BASE}/documents/${DOCUMENT_ID}`]: () => {
      filtered.length = 0;
      return { status: 204 };
    },
  });
  await app.waitFor(`id:document-row-${DOCUMENT_ID_READY}`);
  await app.waitFor(`id:collection-select-${COLLECTION_ID}`);

  await app.press(`id:collection-select-${COLLECTION_ID}`);
  await app.waitFor(`id:document-row-${DOCUMENT_ID}`);
  await app.waitFor(`id:document-row-${DOCUMENT_ID_READY}`, { state: "gone" });
  expect(
    app
      .requests()
      .some(
        (request) =>
          request.method === "GET" &&
          request.url === `${BASE}/documents?collection_id=${COLLECTION_ID}`,
      ),
  ).toBe(true);

  app.onDialog(() => "删除");
  await app.press(`id:document-delete-${DOCUMENT_ID}`);
  await app.waitFor(`id:document-row-${DOCUMENT_ID}`, { state: "gone" });
  expect(
    app
      .requests()
      .some(
        (request) =>
          request.method === "DELETE" && request.url === `${BASE}/documents/${DOCUMENT_ID}`,
      ),
  ).toBe(true);
});
