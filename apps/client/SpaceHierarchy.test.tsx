import { expect, open, test } from "nsh/test";
import type { StubRequest, StubResponse } from "nsh/test";

import {
  MODELS,
  PROJECT_ALPHA,
  SESSION_ALPHA,
  USAGE_SUMMARY,
} from "./src/api-fixtures";

const BASE = "https://api.lanting.example";
const TENANT_ID = "00000000-0000-0000-0000-000000000aa0";
const USER_ID = "00000000-0000-0000-0000-000000000aa1";
const ROOT_ID = "00000000-0000-0000-0000-000000000aa2";
const PARENT_ID = "00000000-0000-0000-0000-000000000aa3";
const CHILD_ID = "00000000-0000-0000-0000-000000000aa4";
const CREATED_ID = "00000000-0000-0000-0000-000000000aa5";
const MCP_ID = "00000000-0000-0000-0000-000000000aa6";
const SKILL_ID = "00000000-0000-0000-0000-000000000aa7";
const PLUGIN_ID = "00000000-0000-0000-0000-000000000aa8";

type Routes = Record<
  string,
  StubResponse | ((request: StubRequest) => StubResponse | Promise<StubResponse>)
>;

function me() {
  return {
    user_id: USER_ID,
    email: "owner@example.invalid",
    display_name: "Owner",
    tenant_id: TENANT_ID,
    memberships: [
      {
        space_id: ROOT_ID,
        space_name: "总空间",
        space_description: "",
        parent_space_id: null,
        inherit_from_parent: false,
        role: "owner",
      },
      {
        space_id: PARENT_ID,
        space_name: "研发中心",
        space_description: "父空间",
        parent_space_id: ROOT_ID,
        inherit_from_parent: true,
        role: "owner",
      },
      {
        space_id: CHILD_ID,
        space_name: "前端组",
        space_description: "子空间",
        parent_space_id: PARENT_ID,
        inherit_from_parent: true,
        role: "owner",
      },
    ],
    preferences: {},
  };
}

function workspace(overrides: Routes = {}): Routes {
  return {
    [`GET ${BASE}/auth/config`]: {
      body: { mode: "dev", features: { experimental: true } },
    },
    [`GET ${BASE}/me`]: { body: me() },
    [`GET ${BASE}/sessions`]: { body: [SESSION_ALPHA] },
    [`GET ${BASE}/sessions/${SESSION_ALPHA.id}/messages?limit=200`]: {
      body: [],
    },
    [`GET ${BASE}/projects`]: { body: [PROJECT_ALPHA] },
    [`GET ${BASE}/models`]: { body: MODELS },
    [`GET ${BASE}/usage`]: { body: USAGE_SUMMARY },
    [`GET ${BASE}/agents`]: { body: [] },
    [`GET ${BASE}/prompts`]: { body: [] },
    [`GET ${BASE}/notifications?limit=50`]: { body: [] },
    [`GET ${BASE}/members`]: { body: [] },
    [`GET ${BASE}/invitations`]: { body: [] },
    [`GET ${BASE}/space/settings`]: {
      body: {
        allowed_models: [],
        allowed_ip_cidrs: [],
        agent_store_browsing_enabled: true,
        agent_store_publishing_enabled: true,
        default_model: null,
        workspace_instructions: "",
        retention_days: null,
        run_quota_per_day: null,
        member_run_quota_per_day: null,
        legal_hold: false,
        legal_hold_reason: "",
        legal_hold_updated_at: null,
        updated_at: "2026-01-01T00:00:00Z",
      },
    },
    ...overrides,
  };
}

const TEAM_CONFIG = {
  space: {
    id: CHILD_ID,
    name: "前端组",
    description: "子空间",
    parent_space_id: PARENT_ID,
    inherit_from_parent: true,
  },
  parent_space_id: PARENT_ID,
  inherit_from_parent: true,
  ancestors: [
    { id: PARENT_ID, name: "研发中心", inherit_from_parent: true },
    { id: CHILD_ID, name: "前端组", inherit_from_parent: true },
  ],
  default_model: MODELS[0].id,
  allowed_models: [MODELS[0].id],
  workspace_instructions: "父空间规则\n\n子空间规则",
  models: [MODELS[0]],
  mcp_servers: [
    {
      id: MCP_ID,
      name: "团队知识 MCP",
      transport: "http",
      endpoint: "https://mcp.example.invalid/team",
      has_bearer: false,
      oauth_enabled: false,
      oauth_connected: false,
      oauth_connections: [],
      allowed_tools: [],
      approval_policy: "ask",
      enabled: true,
    },
  ],
  skills: [
    {
      id: SKILL_ID,
      name: "团队发布 Skill",
      description: "继承自父空间",
      version: "1.2.0",
      body: "release",
      scripts: [],
      assets: [],
      enabled: true,
    },
  ],
  plugins: [
    {
      id: PLUGIN_ID,
      plugin_id: "team.release",
      name: "发布插件",
      version: "2.0.0",
      description: "服务端下发",
      manifest_url: "https://plugins.example.invalid/release.json",
      enabled: true,
    },
  ],
};

test("客户端展示服务端下发的团队配置与父空间继承", async () => {
  const app = await open("./App.tsx", {
    width: 1280,
    height: 800,
    platform: "macos",
    storage: {
      "auth.token": "test-token",
      "workspace.active_space": CHILD_ID,
    },
    network: workspace({
      [`GET ${BASE}/workspace/config`]: { body: TEAM_CONFIG },
    }),
  });

  await app.press("id:settings-button");
  await app.waitFor("id:settings-tab-teamConfig");
  await app.press("id:settings-tab-teamConfig");
  await app.waitFor("id:team-config-space-meta");

  expect(app.texts().some((text) => text.includes("团队知识 MCP"))).toBe(true);
  expect(app.texts().some((text) => text.includes("团队发布 Skill"))).toBe(true);
  expect(app.texts().some((text) => text.includes("发布插件"))).toBe(true);
  expect(app.texts().some((text) => text.includes("父空间规则"))).toBe(true);
  expect(
    app.texts().some((text) =>
      text.includes("子空间 · 默认继承父空间配置"),
    ),
  ).toBe(true);
});

test("创建子空间时提交基础信息和父空间继承选项", async () => {
  let createdBody: Record<string, unknown> | null = null;
  const app = await open("./App.tsx", {
    width: 1280,
    height: 800,
    platform: "macos",
    storage: {
      "auth.token": "test-token",
      "workspace.active_space": ROOT_ID,
    },
    network: workspace({
      [`POST ${BASE}/spaces`]: (request) => {
        createdBody = JSON.parse(request.body ?? "{}") as Record<string, unknown>;
        return {
          status: 201,
          body: {
            space_id: CREATED_ID,
            space_name: "客户端组",
            space_description: "负责客户端",
            parent_space_id: PARENT_ID,
            inherit_from_parent: true,
            role: "owner",
          },
        };
      },
    }),
  });

  await app.press("id:settings-button");
  await app.waitFor("id:settings-tab-workspace");
  await app.press("id:settings-tab-workspace");
  await app.waitFor("id:new-space-name");
  await app.type("id:new-space-name", "客户端组");
  await app.type("id:new-space-description", "负责客户端");
  await app.type("id:new-space-instructions", "遵循客户端规范");
  await app.press("id:new-space-parent");
  await app.waitFor("text:研发中心");
  await app.press("text:研发中心");
  await app.press("id:create-space");

  await app.waitFor("text:空间已创建并完成基础信息初始化");
  expect(createdBody).toEqual({
    name: "客户端组",
    description: "负责客户端",
    parent_space_id: PARENT_ID,
    inherit_from_parent: true,
    default_model: null,
    workspace_instructions: "遵循客户端规范",
  });
});
