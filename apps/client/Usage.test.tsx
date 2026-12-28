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
const BREAKDOWN_URL =
  `GET ${BASE}/usage/breakdown?from=2026-01-01T00%3A00%3A00.000Z&to=2026-01-31T00%3A00%3A00.000Z`;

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

test("设置页用量面板展示按模型/成员/日期拆分", async () => {
  const app = await open("./App.tsx", {
    width: 1280,
    height: 800,
    platform: "macos",
    clock: { time: Date.UTC(2026, 0, 31, 0, 0, 0) },
    storage: {
      "auth.token": "test-token",
      "workspace.active_space": SPACE_ID,
    },
    network: workspace({
      [BREAKDOWN_URL]: {
        body: {
          total: { input_tokens: 120, output_tokens: 30, runs: 3 },
          by_model: [
            {
              provider: "openai",
              model: "gpt-4o",
              input_tokens: 120,
              output_tokens: 30,
              runs: 3,
            },
          ],
          by_day: [
            {
              date: "2026-01-30",
              input_tokens: 120,
              output_tokens: 30,
              runs: 3,
            },
          ],
          by_member: [
            {
              user_id: USER_ID,
              display_name: "Member",
              email: "member@example.invalid",
              input_tokens: 120,
              output_tokens: 30,
              runs: 3,
            },
          ],
        },
      },
    }),
  });

  await app.press("id:settings-button");
  await app.waitFor("id:settings-tab-usage");
  await app.press("id:settings-tab-usage");
  await app.waitFor("id:usage-panel");
  await app.waitFor("id:usage-total-runs");
  expect(app.texts()).toContain("3");
  expect(app.shows("id:usage-model-openai:gpt-4o")).toBe(true);
  expect(app.shows("id:usage-member-Member")).toBe(true);
  expect(app.shows("id:usage-day-2026-01-30")).toBe(true);
});
