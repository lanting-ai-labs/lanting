import { expect, open, test } from "nsh/test";
import type { StubRequest, StubResponse } from "nsh/test";

import {
  COMPUTER_CREATED,
  COMPUTER_ID,
  COMPUTER_ID_CREATED,
  COMPUTER_QUOTA_EXCEEDED_BODY,
  COMPUTERS,
  COMPUTER_READY,
  COMPUTER_SUSPENDED,
} from "./src/computer-fixtures";
import { MODELS, PROJECT_ALPHA, SESSION_ALPHA, USAGE_SUMMARY } from "./src/api-fixtures";
import type { Computer, EnvironmentProfile, EnvironmentSecret } from "./src/api";

const BASE = "https://api.lanting.example";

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
    [`GET ${BASE}/computers`]: { body: COMPUTERS },
    [`GET ${BASE}/environments`]: { body: [] },
    [`GET ${BASE}/me/environment-secrets`]: { body: [] },
    ...overrides,
  };
}

async function openComputers(overrides: Routes = {}) {
  const app = await open("./App.tsx", {
    width: 1280,
    height: 800,
    platform: "macos",
    storage: { "auth.token": "test-token" },
    network: baseRoutes(overrides),
  });
  await app.press("id:settings-button");
  await app.waitFor("id:settings-tab-computers");
  await app.press("id:settings-tab-computers");
  await app.waitFor("id:computer-panel");
  return app;
}

test("云电脑列表渲染名称、状态徽标、规格与到期时间", async () => {
  const app = await openComputers();
  await app.waitFor(`id:computer-row-${COMPUTER_ID}`);
  await app.waitFor(`id:computer-row-${COMPUTER_SUSPENDED.id}`);

  expect(app.shows(`id:computer-status-${COMPUTER_ID}`)).toBe(true);
  expect(app.shows(`id:computer-status-${COMPUTER_SUSPENDED.id}`)).toBe(true);

  const texts = app.texts();
  expect(texts).toContain("dev-box");
  expect(texts).toContain("build-box");
  expect(texts).toContain("ready");
  expect(texts).toContain("suspended");
  expect(texts.some((text) => text.includes("2 vCPU"))).toBe(true);
  expect(texts.some((text) => text.includes("4096 MB"))).toBe(true);
  expect(texts.some((text) => text.includes("ubuntu-24.04"))).toBe(true);
  expect(texts.some((text) => text.includes("2023-11-15T22:13:20Z"))).toBe(true);
});

test("创建云电脑后刷新列表", async () => {
  const computers: Computer[] = [COMPUTER_READY];
  const app = await openComputers({
    [`GET ${BASE}/computers`]: () => ({ body: computers }),
    [`POST ${BASE}/computers`]: (request) => {
      const body = JSON.parse(request.body ?? "{}") as {
        name?: string;
        image?: string;
        cpu_limit?: number;
        memory_mb?: number;
      };
      const created: Computer = {
        ...COMPUTER_CREATED,
        name: body.name ?? COMPUTER_CREATED.name,
        image: body.image ?? COMPUTER_CREATED.image,
        cpu_limit: body.cpu_limit ?? COMPUTER_CREATED.cpu_limit,
        memory_mb: body.memory_mb ?? COMPUTER_CREATED.memory_mb,
      };
      computers.push(created);
      return { status: 201, body: created };
    },
  });
  await app.waitFor(`id:computer-row-${COMPUTER_ID}`);

  await app.type("id:computer-name-input", "new-box");
  await app.type("id:computer-image-input", "ubuntu-24.04");
  await app.type("id:computer-cpu-input", "4");
  await app.type("id:computer-memory-input", "8192");
  await app.press("id:computer-create");
  await app.waitFor(`id:computer-row-${COMPUTER_ID_CREATED}`);

  expect(app.texts()).toContain("new-box");
  expect(app.texts()).toContain("provisioning");

  const post = app
    .requests()
    .find((request) => request.method === "POST" && request.url === `${BASE}/computers`);
  expect(JSON.parse(post?.body ?? "{}")).toEqual({
    name: "new-box",
    image: "ubuntu-24.04",
    cpu_limit: 4,
    memory_mb: 8192,
  });
  const listRequests = app
    .requests()
    .filter((request) => request.method === "GET" && request.url === `${BASE}/computers`);
  expect(listRequests.length).toBeGreaterThanOrEqual(2);
});

test("可以创建环境并用环境配置创建云电脑", async () => {
  const computers: Computer[] = [];
  let environments: EnvironmentProfile[] = [];
  let secrets: EnvironmentSecret[] = [];
  const profile: EnvironmentProfile = {
    id: "00000000-0000-0000-0000-000000000201",
    space_id: "00000000-0000-0000-0000-0000000000a1",
    name: "rust-dev",
    description: "Rust development",
    image: "ubuntu-24.04",
    cpu_limit: 4,
    memory_mb: 8192,
    install_script: "rustup toolchain install stable",
    start_script: "cargo fetch",
    env_vars: { RUST_LOG: "debug" },
    required_secrets: ["API_KEY", "WIREGUARD_CONFIG"],
    network_secrets: ["API_KEY"],
    vpn_secret: "WIREGUARD_CONFIG",
    allowed_hosts: [".github.com", "api.openai.com"],
    published: true,
    visibility: "space",
    created_by_user_id: "00000000-0000-0000-0000-0000000000d2",
    can_edit: true,
    created_at: "2023-11-14T22:13:20Z",
    updated_at: "2023-11-14T22:13:20Z",
  };
  const app = await openComputers({
    [`GET ${BASE}/environments`]: () => ({ body: environments }),
    [`GET ${BASE}/me/environment-secrets`]: () => ({ body: secrets }),
    [`PUT ${BASE}/me/environment-secrets/API_KEY`]: (request) => {
      const body = JSON.parse(request.body ?? "{}") as { value: string };
      expect(body.value).toBe("placeholder-secret");
      const secret: EnvironmentSecret = {
        id: "00000000-0000-0000-0000-000000000301",
        name: "API_KEY",
        created_at: "2023-11-14T22:13:20Z",
        updated_at: "2023-11-14T22:13:20Z",
      };
      secrets = [secret];
      return { body: secret };
    },
    [`POST ${BASE}/environments`]: (request) => {
      const body = JSON.parse(request.body ?? "{}");
      expect(body).toMatchObject({
        name: "rust-dev",
        description: "Rust development",
        image: "ubuntu-24.04",
        cpu_limit: 4,
        memory_mb: 8192,
        install_script: "rustup toolchain install stable",
        start_script: "cargo fetch",
        env_vars: { RUST_LOG: "debug" },
        required_secrets: ["API_KEY", "WIREGUARD_CONFIG"],
        network_secrets: ["API_KEY"],
        vpn_secret: "WIREGUARD_CONFIG",
        allowed_hosts: [".github.com", "api.openai.com"],
        visibility: "space",
        published: true,
      });
      environments = [profile];
      return { status: 201, body: profile };
    },
    [`GET ${BASE}/computers`]: () => ({ body: computers }),
    [`POST ${BASE}/computers`]: (request) => {
      const body = JSON.parse(request.body ?? "{}");
      expect(body).toEqual({ environment_id: profile.id });
      const created: Computer = {
        ...COMPUTER_CREATED,
        id: COMPUTER_ID_CREATED,
        name: profile.name,
        image: profile.image,
        cpu_limit: profile.cpu_limit,
        memory_mb: profile.memory_mb,
      };
      computers.push(created);
      return { status: 201, body: created };
    },
  });
  await app.waitFor("id:environment-name-input");
  await app.type("id:environment-name-input", "rust-dev");
  await app.type("id:environment-description-input", "Rust development");
  await app.type("id:environment-image-input", "ubuntu-24.04");
  await app.type("id:environment-cpu-input", "4");
  await app.type("id:environment-memory-input", "8192");
  await app.type("id:environment-install-script", "rustup toolchain install stable");
  await app.type("id:environment-start-script", "cargo fetch");
  await app.type("id:environment-variables", "RUST_LOG=debug");
  await app.type("id:environment-required-secrets", "api_key, wireguard_config");
  await app.type("id:environment-network-secrets", "api_key");
  await app.type("id:environment-vpn-secret", "wireguard_config");
  await app.type("id:environment-allowed-hosts", ".github.com, API.OPENAI.COM");
  await app.press("id:environment-visibility-space");
  await app.press("id:environment-published");
  await app.press("id:environment-save");
  await app.waitFor(`id:environment-row-${profile.id}`);

  await app.type("id:environment-secret-name", "api_key");
  await app.type("id:environment-secret-value", "placeholder-secret");
  await app.press("id:environment-secret-save");
  await app.waitFor("id:environment-secret-row-API_KEY");

  await app.press(`id:computer-environment-${profile.id}`);
  await app.press("id:computer-create");
  await app.waitFor(`id:computer-row-${COMPUTER_ID_CREATED}`);
});

test("打开终端挂载终端视图并在断开后显示重连提示", async () => {
  const app = await openComputers();
  await app.waitFor(`id:computer-terminal-${COMPUTER_ID}`);

  await app.press(`id:computer-terminal-${COMPUTER_ID}`);
  await app.waitFor("id:computer-terminal-panel");
  await app.waitFor("id:computer-terminal-closed");
  expect(app.shows("id:computer-terminal-reconnect")).toBe(true);
  expect(app.shows("id:computer-terminal-close")).toBe(true);
});

test("409 computer_quota_exceeded 在面板内显示为错误条", async () => {
  const app = await openComputers({
    [`POST ${BASE}/computers`]: { status: 409, body: COMPUTER_QUOTA_EXCEEDED_BODY },
  });
  await app.waitFor(`id:computer-row-${COMPUTER_ID}`);

  await app.type("id:computer-name-input", "third-box");
  await app.press("id:computer-create");
  await app.waitFor("id:computer-error");

  const errorTexts = app.texts();
  expect(errorTexts.some((text) => text.includes("computer_quota_exceeded"))).toBe(true);
  expect(errorTexts.some((text) => text.includes("配额"))).toBe(true);
  expect(app.shows(`id:computer-row-${COMPUTER_ID}`)).toBe(true);
});

test("文件树可以列目录并在工作区运行命令", async () => {
  const app = await openComputers({
    [`GET ${BASE}/computers/${COMPUTER_ID}/fs?path=.`]: {
      body: {
        path: ".",
        entries: [{ name: "README.md", kind: "file", size: 5 }],
      },
    },
    [`POST ${BASE}/computers/${COMPUTER_ID}/exec`]: {
      body: {
        stdout: "ok\n",
        stderr: "",
        exit_code: 0,
        stdout_truncated: false,
        stderr_truncated: false,
      },
    },
  });
  await app.waitFor(`id:computer-row-${COMPUTER_ID}`);

  await app.press(`id:computer-files-${COMPUTER_ID}`);
  await app.waitFor("id:computer-workspace-panel");
  await app.waitFor("id:computer-fs-entry-README.md");
  expect(app.texts().some((text) => text.includes("README.md"))).toBe(true);

  await app.type("id:computer-command-input", "pwd");
  await app.press("id:computer-command-run");
  await app.waitFor("id:computer-command-output");
  expect(app.texts().some((text) => text.includes("exit 0"))).toBe(true);

  const exec = app
    .requests()
    .find((request) => request.method === "POST" && request.url.endsWith("/exec"));
  expect(JSON.parse(exec?.body ?? "{}")).toEqual({ command: "pwd", cwd: "." });
});

test("桌面按钮用 WebView 打开同一个串流播放页", async () => {
  const app = await openComputers();
  await app.waitFor(`id:computer-desktop-${COMPUTER_ID}`);
  await app.press(`id:computer-desktop-${COMPUTER_ID}`);
  await app.waitFor("id:computer-desktop-panel");
  expect(app.shows("id:computer-desktop-webview")).toBe(true);
  expect(app.texts().some((text) => text.includes("桌面串流"))).toBe(true);
});

test("浏览器控制面板可以打开页面、点击、输入并查看截图", async () => {
  const actions: Array<Record<string, unknown>> = [];
  const app = await openComputers({
    [`POST ${BASE}/computers/${COMPUTER_ID}/browser`]: (request) => {
      const body = JSON.parse(request.body ?? "{}") as Record<string, unknown>;
      actions.push(body);
      return {
        body: {
          action: body.action,
          url: "https://example.com/",
          title: "Example Domain",
          text: "Example Domain body",
          elements: [
            {
              ref: "1",
              tag: "a",
              text: "More information",
              href: "https://iana.org/domains/example",
            },
          ],
          screenshot_png_base64:
            body.action === "screenshot" ? "QUJD" : undefined,
        },
      };
    },
  });
  await app.waitFor(`id:computer-browser-${COMPUTER_ID}`);
  await app.press(`id:computer-browser-${COMPUTER_ID}`);
  await app.waitFor("id:computer-browser-panel");

  await app.type("id:computer-browser-url", "https://example.com");
  await app.press("id:computer-browser-open");
  await app.waitFor("id:computer-browser-title");
  expect(app.texts()).toContain("Example Domain");
  await app.waitFor("id:computer-browser-element-1");
  await app.press("id:computer-browser-element-1");
  await app.press("id:computer-browser-click");
  await app.type("id:computer-browser-text", "hello");
  await app.press("id:computer-browser-type");
  await app.press("id:computer-browser-screenshot");
  await app.waitFor("id:computer-browser-screenshot-image");

  expect(actions.map((item) => item.action)).toEqual([
    "open",
    "click",
    "type",
    "screenshot",
  ]);
  expect(actions[0]).toEqual({ action: "open", url: "https://example.com" });
  expect(actions[1]).toEqual({ action: "click", ref: "1" });
  expect(actions[2]).toEqual({ action: "type", ref: "1", text: "hello" });
  expect(actions[3]).toEqual({ action: "screenshot", full_page: true });
});
