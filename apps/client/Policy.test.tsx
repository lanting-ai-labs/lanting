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
    [`GET ${BASE}/usage`]: { body: USAGE_SUMMARY },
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
      [`GET ${BASE}/space/settings`]: {
        body: {
          allowed_models: [],
          retention_days: 30,
          run_quota_per_day: 100,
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
            retention_days: body.retention_days ?? null,
            run_quota_per_day: body.run_quota_per_day ?? null,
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
  await app.waitFor("id:policy-run-quota");
  await app.clear("id:policy-run-quota");
  await app.type("id:policy-run-quota", "25");
  await app.clear("id:policy-retention-days");
  await app.type("id:policy-retention-days", "14");
  await app.press("id:policy-legal-hold");
  await app.type("id:policy-legal-hold-reason", "Case 2026-42");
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
  expect(JSON.parse(patch?.body ?? "{}").legal_hold).toBe(true);
  expect(JSON.parse(patch?.body ?? "{}").legal_hold_reason).toBe("Case 2026-42");
});
