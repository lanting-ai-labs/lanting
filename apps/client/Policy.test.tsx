import { expect, open, test } from "nsh/test";
import type { StubRequest, StubResponse } from "nsh/test";

import {
  MODELS,
  PROJECT_ALPHA,
  SESSION_ALPHA,
  USAGE_SUMMARY,
} from "./src/api-fixtures";

const BASE = "https://api.lanting.example";
const SPACE_ID = "00000000-0000-0000-0000-0000000007f1";
const USER_ID = "00000000-0000-0000-0000-0000000007f2";
const DOMAIN_ID = "00000000-0000-0000-0000-0000000007f3";

type Routes = Record<
  string,
  StubResponse | ((request: StubRequest) => StubResponse | Promise<StubResponse>)
>;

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
        tenant_id: "00000000-0000-0000-0000-0000000007f0",
        memberships: [{ space_id: SPACE_ID, space_name: "General", role: "owner" }],
        preferences: {},
      },
    },
    [`GET ${BASE}/sessions`]: { body: [SESSION_ALPHA] },
    [`GET ${BASE}/sessions/${SESSION_ALPHA.id}/messages?limit=200`]: { body: [] },
    [`GET ${BASE}/projects`]: { body: [PROJECT_ALPHA] },
    [`GET ${BASE}/models`]: { body: MODELS },
    [`GET ${BASE}/models?all=true`]: { body: MODELS },
    [`GET ${BASE}/usage`]: { body: USAGE_SUMMARY },
    [`GET ${BASE}/space/audit-webhook`]: {
      body: {
        configured: false,
        enabled: false,
        endpoint: null,
        secret_configured: false,
        last_delivery_at: null,
        last_error: null,
        consecutive_failures: 0,
      },
    },
    ...overrides,
  };
}

test("策略面板可以设置会话保留天数", async () => {
  const app = await open("./App.tsx", {
    width: 1280,
    height: 800,
    platform: "macos",
    storage: {
      "auth.token": "test-token",
      "workspace.active_space": SPACE_ID,
    },
    network: workspace({
      [`GET ${BASE}/space/domains`]: { body: [] },
      [`GET ${BASE}/space/settings`]: {
        body: {
          allowed_models: [],
          allowed_ip_cidrs: ["203.0.113.0/24"],
          agent_store_browsing_enabled: true,
          agent_store_publishing_enabled: true,
          default_model: "openai:gpt-4o",
          workspace_instructions: "Initial workspace guidance",
          retention_days: 30,
          run_quota_per_day: 100,
          member_run_quota_per_day: 20,
          legal_hold: false,
          legal_hold_reason: "",
          legal_hold_updated_at: null,
          updated_at: "2026-01-01T00:00:00Z",
        },
      },
      [`PATCH ${BASE}/space/settings`]: (request) => {
        const body = JSON.parse(request.body ?? "{}");
        return {
          body: {
            allowed_models: body.allowed_models ?? [],
            allowed_ip_cidrs: body.allowed_ip_cidrs ?? [],
            agent_store_browsing_enabled:
              body.agent_store_browsing_enabled ?? true,
            agent_store_publishing_enabled:
              body.agent_store_publishing_enabled ?? true,
            default_model: body.default_model ?? null,
            workspace_instructions: body.workspace_instructions ?? "",
            retention_days: body.retention_days ?? null,
            run_quota_per_day: body.run_quota_per_day ?? null,
            member_run_quota_per_day: body.member_run_quota_per_day ?? null,
            legal_hold: body.legal_hold ?? false,
            legal_hold_reason: body.legal_hold ? (body.legal_hold_reason ?? "") : "",
            legal_hold_updated_at: body.legal_hold
              ? "2026-01-01T00:00:00Z"
              : null,
            updated_at: "2026-01-01T00:00:00Z",
          },
        };
      },
    }),
  });

  await app.press("id:settings-button");
  await app.waitFor("id:settings-tab-policy");
  await app.press("id:settings-tab-policy");
  await app.waitFor("id:policy-retention-days");
  await app.waitFor("id:policy-default-model");
  await app.waitFor("id:policy-workspace-instructions");
  await app.waitFor("id:policy-run-quota");
  await app.waitFor("id:policy-member-run-quota");
  await app.waitFor("id:policy-allowed-ip-cidrs");
  await app.press("id:policy-default-model");
  await app.waitFor("text:Claude Sonnet 4.5");
  await app.press("text:Claude Sonnet 4.5 >> nth=1");
  await app.clear("id:policy-workspace-instructions");
  await app.type(
    "id:policy-workspace-instructions",
    "Use workspace guidance",
  );
  await app.clear("id:policy-allowed-ip-cidrs");
  await app.type(
    "id:policy-allowed-ip-cidrs",
    "203.0.113.0/24, 2001:db8::/32",
  );
  await app.clear("id:policy-run-quota");
  await app.type("id:policy-run-quota", "25");
  await app.clear("id:policy-member-run-quota");
  await app.type("id:policy-member-run-quota", "12");
  await app.clear("id:policy-retention-days");
  await app.type("id:policy-retention-days", "14");
  await app.press("id:policy-legal-hold");
  await app.type("id:policy-legal-hold-reason", "Case 2026-42");
  await app.press("id:policy-agent-store-publishing");
  await app.press("id:policy-save");
  await app.waitUntil(() =>
    app
      .requests()
      .some(
        (request) =>
          request.method === "PATCH" && request.url === `${BASE}/space/settings`,
      ),
  );
  const patch = app
    .requests()
    .find(
      (request) =>
        request.method === "PATCH" && request.url === `${BASE}/space/settings`,
    );
  expect(JSON.parse(patch?.body ?? "{}").retention_days).toBe(14);
  expect(JSON.parse(patch?.body ?? "{}").run_quota_per_day).toBe(25);
  expect(JSON.parse(patch?.body ?? "{}").member_run_quota_per_day).toBe(12);
  expect(JSON.parse(patch?.body ?? "{}").default_model).toBe(
    "anthropic:claude-sonnet-4-5",
  );
  expect(JSON.parse(patch?.body ?? "{}").workspace_instructions).toBe(
    "Use workspace guidance",
  );
  expect(JSON.parse(patch?.body ?? "{}").allowed_ip_cidrs).toEqual([
    "203.0.113.0/24",
    "2001:db8::/32",
  ]);
  expect(JSON.parse(patch?.body ?? "{}").legal_hold).toBe(true);
  expect(JSON.parse(patch?.body ?? "{}").legal_hold_reason).toBe("Case 2026-42");
  expect(JSON.parse(patch?.body ?? "{}").agent_store_browsing_enabled).toBe(true);
  expect(JSON.parse(patch?.body ?? "{}").agent_store_publishing_enabled).toBe(false);
});

test("策略面板可以验证并移除工作区域名", async () => {
  let domains: Array<Record<string, unknown>> = [];
  const app = await open("./App.tsx", {
    width: 1280,
    height: 800,
    platform: "macos",
    storage: {
      "auth.token": "test-token",
      "workspace.active_space": SPACE_ID,
    },
    network: workspace({
      [`GET ${BASE}/space/settings`]: {
        body: {
          allowed_models: [],
          retention_days: null,
          run_quota_per_day: null,
          member_run_quota_per_day: null,
          legal_hold: false,
          legal_hold_reason: "",
          legal_hold_updated_at: null,
          updated_at: "2026-01-01T00:00:00Z",
        },
      },
      [`GET ${BASE}/space/domains`]: () => ({ body: domains }),
      [`POST ${BASE}/space/domains`]: (request) => {
        const body = JSON.parse(request.body ?? "{}");
        const created = {
          id: DOMAIN_ID,
          domain: body.domain,
          auto_join_role: body.auto_join_role,
          verified: false,
          verification_token: "lanting-verify-placeholder",
          verification_record: `_lanting.${body.domain}`,
          verification_value: "lanting-verification=lanting-verify-placeholder",
          verified_at: null,
          created_at: "2026-01-01T00:00:00Z",
          updated_at: "2026-01-01T00:00:00Z",
        };
        domains = [created];
        return { status: 201, body: created };
      },
      [`POST ${BASE}/space/domains/${DOMAIN_ID}/verify`]: () => {
        const verified = {
          ...domains[0],
          verified: true,
          verification_token: null,
          verification_record: null,
          verification_value: null,
          verified_at: "2026-01-01T00:01:00Z",
        };
        domains = [verified];
        return { body: verified };
      },
      [`DELETE ${BASE}/space/domains/${DOMAIN_ID}`]: () => {
        domains = [];
        return { status: 204 };
      },
    }),
  });

  await app.press("id:settings-button");
  await app.waitFor("id:settings-tab-policy");
  await app.press("id:settings-tab-policy");
  await app.waitFor("id:workspace-domain-input");
  await app.type("id:workspace-domain-input", "Docs.Example.COM");
  await app.press("id:workspace-domain-add");
  await app.waitFor(`id:workspace-domain-verify-${DOMAIN_ID}`);

  const post = app
    .requests()
    .find(
      (request) =>
        request.method === "POST" && request.url === `${BASE}/space/domains`,
    );
  expect(JSON.parse(post?.body ?? "{}")).toEqual({
    domain: "Docs.Example.COM",
    auto_join_role: "member",
  });
  await app.waitFor("text:/_lanting.Docs.Example.COM/");

  await app.press(`id:workspace-domain-verify-${DOMAIN_ID}`);
  await app.waitUntil(() =>
    app
      .requests()
      .some(
        (request) =>
          request.method === "POST" &&
          request.url === `${BASE}/space/domains/${DOMAIN_ID}/verify`,
      ),
  );
  await app.waitFor("text:/已验证/");

  app.onDialog(() => "移除");
  await app.press(`id:workspace-domain-delete-${DOMAIN_ID}`);
  await app.waitUntil(() =>
    app
      .requests()
      .some(
        (request) =>
          request.method === "DELETE" &&
          request.url === `${BASE}/space/domains/${DOMAIN_ID}`,
      ),
  );
});

test("策略面板可以配置并测试审计日志外送", async () => {
  let webhook = {
    configured: false,
    enabled: false,
    endpoint: null as string | null,
    secret_configured: false,
    secret: null as string | null,
    last_delivery_at: null as string | null,
    last_error: null as string | null,
    consecutive_failures: 0,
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
      [`GET ${BASE}/space/settings`]: {
        body: {
          allowed_models: [],
          allowed_ip_cidrs: [],
          retention_days: null,
          run_quota_per_day: null,
          member_run_quota_per_day: null,
          legal_hold: false,
          legal_hold_reason: "",
          legal_hold_updated_at: null,
          updated_at: "2026-01-01T00:00:00Z",
        },
      },
      [`GET ${BASE}/space/domains`]: { body: [] },
      [`GET ${BASE}/space/audit-webhook`]: () => ({ body: webhook }),
      [`PUT ${BASE}/space/audit-webhook`]: (request) => {
        const body = JSON.parse(request.body ?? "{}");
        webhook = {
          ...webhook,
          configured: true,
          enabled: body.enabled,
          endpoint: body.url ?? webhook.endpoint,
          secret_configured: true,
          secret: "lanting_whsec_created",
        };
        return { body: webhook };
      },
      [`POST ${BASE}/space/audit-webhook/rotate-secret`]: () => {
        webhook = { ...webhook, secret: "lanting_whsec_rotated" };
        return { body: webhook };
      },
      [`POST ${BASE}/space/audit-webhook/test`]: { status: 202 },
    }),
  });

  await app.press("id:settings-button");
  await app.waitFor("id:settings-tab-policy");
  await app.press("id:settings-tab-policy");
  await app.waitFor("id:audit-webhook-url");
  await app.type("id:audit-webhook-url", "https://siem.example.invalid/audit");
  await app.press("id:audit-webhook-enabled");
  await app.press("id:audit-webhook-save");
  await app.waitFor("id:audit-webhook-secret");
  await app.waitFor("text:/lanting_whsec_created/");

  const put = app
    .requests()
    .find(
      (request) =>
        request.method === "PUT" &&
        request.url === `${BASE}/space/audit-webhook`,
    );
  expect(JSON.parse(put?.body ?? "{}")).toEqual({
    enabled: true,
    url: "https://siem.example.invalid/audit",
  });

  await app.press("id:audit-webhook-rotate");
  await app.waitFor("text:/lanting_whsec_rotated/");
  await app.press("id:audit-webhook-test");
  await app.waitUntil(() =>
    app
      .requests()
      .some(
        (request) =>
          request.method === "POST" &&
          request.url === `${BASE}/space/audit-webhook/test`,
      ),
  );
});
