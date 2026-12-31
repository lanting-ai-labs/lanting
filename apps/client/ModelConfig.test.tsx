import { expect, open, test } from "nsh/test";
import type { StubRequest, StubResponse } from "nsh/test";

import { CREDENTIAL_ID, MODELS, USAGE_SUMMARY } from "./src/api-fixtures";
import type { ModelInfo } from "./src/api";

const BASE = "https://api.lanting.example";
const SPACE_ID = "00000000-0000-0000-0000-0000000009f1";
const USER_ID = "00000000-0000-0000-0000-0000000009f2";
const CONFIG_ID = "00000000-0000-0000-0000-0000000009f3";

type Routes = Record<
  string,
  StubResponse | ((request: StubRequest) => StubResponse | Promise<StubResponse>)
>;

function workspace(overrides: Routes = {}): Routes {
  return {
    [`GET ${BASE}/auth/config`]: {
      body: { mode: "password", password_login: true, features: { experimental: true } },
    },
    [`GET ${BASE}/me`]: {
      body: {
        user_id: USER_ID,
        email: "owner@example.invalid",
        display_name: "Owner",
        tenant_id: "00000000-0000-0000-0000-0000000009f0",
        memberships: [{ space_id: SPACE_ID, space_name: "General", role: "owner" }],
        preferences: {},
      },
    },
    [`GET ${BASE}/sessions`]: { body: [] },
    [`GET ${BASE}/projects`]: { body: [] },
    [`GET ${BASE}/models`]: { body: MODELS },
    [`GET ${BASE}/usage`]: { body: USAGE_SUMMARY },
    [`GET ${BASE}/agents`]: { body: [] },
    [`GET ${BASE}/prompts`]: { body: [] },
    [`GET ${BASE}/notifications?limit=50`]: { body: [] },
    [`GET ${BASE}/members`]: { body: [] },
    [`GET ${BASE}/invitations`]: { body: [] },
    [`GET ${BASE}/credentials`]: { body: [] },
    [`GET ${BASE}/model-configs`]: { body: [] },
    ...overrides,
  };
}

test("可以拉取并保存团队模型配置，随后在模型选择器中使用", async () => {
  let saved = false;
  const captured: { body?: Record<string, unknown> } = {};
  const configuredModel: ModelInfo = {
    id: "team-a",
    provider: "openai-compat",
    display_name: "Team A",
    selector: `config:${CONFIG_ID}:team-a`,
    source: "team",
    config_id: CONFIG_ID,
    config_name: "公司模型",
    capabilities: {
      tools: true,
      vision: true,
      reasoning: true,
      prompt_cache: false,
      max_context_tokens: 128000,
      max_output_tokens: 8192,
    },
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
      [`GET ${BASE}/models`]: () => ({
        body: saved ? [...MODELS, configuredModel] : MODELS,
      }),
      [`POST ${BASE}/model-configs/fetch-models`]: {
        body: [
          {
            id: "team-a",
            display_name: "Team A",
            capabilities: {
              tools: true,
              vision: false,
              reasoning: true,
              prompt_cache: false,
              max_context_tokens: 128000,
              max_output_tokens: 8192,
            },
          },
          {
            id: "team-b",
            display_name: "Team B",
            capabilities: {
              tools: true,
              vision: false,
              reasoning: false,
              prompt_cache: false,
              max_context_tokens: 64000,
              max_output_tokens: 4096,
            },
          },
        ],
      },
      [`POST ${BASE}/model-configs`]: (request) => {
        const body = JSON.parse(request.body ?? "{}") as Record<string, unknown>;
        captured.body = body;
        saved = true;
        return {
          status: 201,
          body: {
            id: CONFIG_ID,
            scope: body.scope,
            name: body.name,
            provider: body.provider,
            base_url: body.base_url,
            models: body.models,
            created_at: "2026-01-01T00:00:00Z",
            updated_at: "2026-01-01T00:00:00Z",
          },
        };
      },
    }),
  });

  await app.press("id:settings-button");
  await app.waitFor("id:model-config-new");
  await app.press("id:model-config-new");
  await app.waitFor("id:model-config-name");
  await app.type("id:model-config-name", "公司模型");
  await app.type("id:model-config-base-url", "https://models.example.invalid/v1");
  await app.type("id:model-config-token", "secret-token");
  await app.press("id:model-config-fetch");
  await app.waitFor("id:model-config-model-id-0");
  expect(app.value("id:model-config-model-id-0")).toBe("team-a");
  expect(app.value("id:model-config-model-id-1")).toBe("team-b");
  await app.press("id:model-config-vision-0");
  await app.press("id:model-config-save");
  await app.waitFor("text:模型配置已创建");

  if (!captured.body) throw new Error("model configuration request was not captured");
  expect(captured.body.scope).toBe("team");
  expect(captured.body.name).toBe("公司模型");
  expect(captured.body.base_url).toBe("https://models.example.invalid/v1");
  expect(captured.body.token).toBe("secret-token");
  const models = captured.body.models as Array<{
    id: string;
    capabilities: { vision: boolean };
  }>;
  expect(models).toHaveLength(2);
  expect(models[0]?.id).toBe("team-a");
  expect(models[0]?.capabilities.vision).toBe(true);

  await app.press("id:settings-close");
  await app.waitFor("id:model-trigger");
  await app.press("id:model-trigger");
  await app.waitFor("text:团队 · 公司模型");
  await app.waitFor("text:Team A");
  expect(app.texts()).toContain("团队");
});

test("平台模型服务凭据从服务端 provider 目录中选择并提交规范名称", async () => {
  let submitted: Record<string, unknown> | null = null;
  const app = await open("./App.tsx", {
    width: 1280,
    height: 800,
    platform: "macos",
    storage: {
      "auth.token": "test-token",
      "workspace.active_space": SPACE_ID,
    },
    network: workspace({
      [`GET ${BASE}/providers`]: {
        body: [
          { id: "openai", name: "OpenAI" },
          { id: "anthropic", name: "Anthropic" },
          { id: "gemini", name: "Gemini" },
          { id: "openai-compat", name: "OpenAI-compatible" },
        ],
      },
      [`POST ${BASE}/credentials`]: (request) => {
        submitted = JSON.parse(request.body ?? "{}") as Record<string, unknown>;
        return {
          status: 201,
          body: {
            id: CREDENTIAL_ID,
            provider: submitted.provider,
            base_url: submitted.base_url,
            label: submitted.label,
            created_at: "2026-01-01T00:00:00Z",
          },
        };
      },
    }),
  });

  await app.press("id:settings-button");
  await app.waitFor("id:credential-provider");
  await app.press("id:credential-provider");
  await app.waitFor("text:Anthropic");
  await app.press("text:Anthropic");
  await app.type("id:credential-label", "团队主账号");
  await app.type("id:credential-key", "placeholder-key");
  await app.press("id:credential-add");
  await app.waitUntil(() => submitted !== null);
  expect(submitted).toEqual({
    provider: "anthropic",
    base_url: "https://api.anthropic.com",
    label: "团队主账号",
    api_key: "placeholder-key",
  });
});

test("管理员可以从设置页保存工作区嵌入与语音模型", async () => {
  let submitted: Record<string, unknown> | null = null;
  const embedding = `config:${CONFIG_ID}:team-embed`;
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
          default_model: null,
          embedding_model: null,
          speech_model: null,
          transcription_model: null,
        },
      },
      [`PATCH ${BASE}/space/settings`]: (request) => {
        submitted = JSON.parse(request.body ?? "{}") as Record<string, unknown>;
        return {
          body: {
            allowed_models: [],
            ...submitted,
          },
        };
      },
    }),
  });

  await app.press("id:settings-button");
  await app.press("id:workspace-models-toggle");
  await app.waitFor("id:workspace-embedding-model");
  await app.type("id:workspace-embedding-model", embedding);
  await app.press("id:workspace-models-save");
  await app.waitUntil(() => submitted !== null);

  expect(submitted).toMatchObject({
    default_model: null,
    embedding_model: embedding,
    speech_model: null,
    transcription_model: null,
  });
});
