import { expect, open, test } from "nsh/test";

import {
  MODELS,
  PROJECT_ALPHA,
  SESSION_ALPHA,
  USAGE_SUMMARY,
} from "./src/api-fixtures";

const BASE = "https://api.lanting.example";

function routes() {
  return {
    [`GET ${BASE}/sessions`]: { body: [SESSION_ALPHA] },
    [`GET ${BASE}/sessions/${SESSION_ALPHA.id}/messages?limit=200`]: {
      body: [],
    },
    [`GET ${BASE}/projects`]: { body: [PROJECT_ALPHA] },
    [`GET ${BASE}/models`]: { body: MODELS },
    [`GET ${BASE}/usage`]: { body: USAGE_SUMMARY },
  };
}

test("桌面端边栏可以收起并恢复", async () => {
  const app = await open("./App.tsx", {
    width: 1280,
    height: 800,
    platform: "web",
    storage: { "auth.token": "test-token" },
    network: routes(),
  });

  await app.waitFor(`id:session-row-${SESSION_ALPHA.id}`);
  expect(app.shows(`id:session-row-${SESSION_ALPHA.id}`)).toBe(true);
  await app.press("id:sidebar-toggle");
  await app.waitFor(`id:session-row-${SESSION_ALPHA.id}`, { state: "gone" });
  await app.press("id:sidebar-toggle");
  await app.waitFor(`id:session-row-${SESSION_ALPHA.id}`);
});

test("输入工具默认折叠并在点击加号后展开", async () => {
  const app = await open("./App.tsx", {
    width: 1280,
    height: 800,
    platform: "web",
    storage: { "auth.token": "test-token" },
    network: routes(),
  });

  await app.waitFor("id:composer-tools-toggle");
  expect(app.shows("id:attach-file")).toBe(false);
  await app.press("id:composer-tools-toggle");
  await app.waitFor("id:attach-file");
  await app.press("id:composer-tools-toggle");
  await app.waitFor("id:attach-file", { state: "gone" });
});

test("窄屏通过菜单打开会话边栏并可返回对话", async () => {
  const app = await open("./App.tsx", {
    width: 390,
    height: 844,
    platform: "web",
    storage: { "auth.token": "test-token" },
    network: routes(),
  });

  await app.waitFor("id:chat-title");
  expect(app.shows(`id:session-row-${SESSION_ALPHA.id}`)).toBe(false);
  await app.press("id:sidebar-toggle");
  await app.waitFor(`id:session-row-${SESSION_ALPHA.id}`);
  await app.press("id:mobile-sidebar-close");
  await app.waitFor("id:chat-title");
  expect(app.shows(`id:session-row-${SESSION_ALPHA.id}`)).toBe(false);
});

test("账号菜单的退出应用会请求应用退出", async () => {
  const app = await open("./App.tsx", {
    width: 1280,
    height: 800,
    platform: "macos",
    storage: { "auth.token": "test-token" },
    network: routes(),
  });
  await app.waitFor("id:account-trigger");
  await app.press("id:account-trigger");
  await app.waitFor("text:退出应用");
  await app.press("text:退出应用");
  await app.waitUntil(() => app.quit());
});

test("侧栏移除临时会话群聊搜索并提供账号操作菜单", async () => {
  const app = await open("./App.tsx", {
    width: 1280,
    height: 800,
    platform: "web",
    storage: { "auth.token": "test-token" },
    network: routes(),
  });

  await app.waitFor("id:open-tasks");
  expect(app.shows("id:new-temporary-session")).toBe(false);
  expect(app.shows("id:new-group-chat")).toBe(false);
  expect(app.shows("id:session-search")).toBe(false);
  expect(app.shows("id:quit-app-button")).toBe(false);

  await app.press("id:account-trigger");
  await app.waitFor("text:关于 Lanting");
  await app.waitFor("text:退出登录");
  expect(app.texts()).not.toContain("检查更新");
  await app.press("text:关于 Lanting");
  await app.waitFor("id:about-dialog");
  await app.waitFor("id:about-version");
  await app.waitFor("id:about-check-update");
  await app.press("id:about-close");
  await app.waitFor("id:about-dialog", { state: "gone" });
});
