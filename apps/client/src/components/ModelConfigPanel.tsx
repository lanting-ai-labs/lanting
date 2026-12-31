import { signal, Text, token, View } from "nsh";
import { AlertDialog, Button, Checkbox, Input, Select } from "nsh/base";
import type { SelectItem } from "nsh/base";

import {
  createModelConfig,
  deleteModelConfig,
  fetchModelConfigModels,
  listModelConfigs,
  updateModelConfig,
} from "../api";
import type {
  ModelCapabilities,
  ModelConfig,
  ModelConfigModel,
  ModelConfigScope,
} from "../api";
import { describeError } from "../format";
import { UiIcon } from "./UiIcon";

const providerItems: SelectItem[] = [
  { value: "openai-compat", title: "OpenAI 兼容接口" },
  { value: "openai", title: "OpenAI" },
  { value: "anthropic", title: "Anthropic" },
  { value: "gemini", title: "Gemini" },
];

const fieldStyle = {
  paddingHorizontal: 10,
  paddingVertical: 9,
  borderWidth: 1,
  borderColor: token("input"),
  borderRadius: 8,
};

function conservativeCapabilities(): ModelCapabilities {
  return {
    tools: false,
    vision: false,
    reasoning: false,
    prompt_cache: false,
    max_context_tokens: 8192,
    max_output_tokens: 1024,
  };
}

function parsePositiveInt(raw: string): number {
  const value = Number(raw.replace(/[^0-9]/g, ""));
  return Number.isFinite(value) && value > 0 ? Math.floor(value) : 0;
}

function contextLabel(value: number): string {
  if (value >= 1_000_000) return `${Math.round(value / 100_000) / 10}M`;
  if (value >= 1_000) return `${Math.round(value / 1_000)}K`;
  return String(value);
}

function capabilityLabel(model: ModelConfigModel): string {
  const parts = [contextLabel(model.capabilities.max_context_tokens)];
  if (model.capabilities.vision) parts.push("多模态");
  if (model.capabilities.tools) parts.push("工具");
  if (model.capabilities.reasoning) parts.push("思考");
  return parts.join(" · ");
}

export interface ModelConfigPanelProps {
  canManageTeam?: boolean;
  onChanged?: () => void;
}

export function ModelConfigPanel(props: ModelConfigPanelProps = {}) {
  const configs = signal<ModelConfig[]>([]);
  const scope = signal<ModelConfigScope>(
    props.canManageTeam === false ? "personal" : "team",
  );
  const formOpen = signal(false);
  const editingId = signal<string | null>(null);
  const name = signal("");
  const provider = signal("openai-compat");
  const baseUrl = signal("");
  const token = signal("");
  const models = signal<ModelConfigModel[]>([]);
  const message = signal<string | null>(null);
  const error = signal<string | null>(null);
  const busy = signal(false);
  const fetching = signal(false);

  const load = async (): Promise<void> => {
    try {
      configs.set(await listModelConfigs());
    } catch (err) {
      error.set(describeError(err));
    }
  };
  void load();

  const resetForm = (): void => {
    formOpen.set(false);
    editingId.set(null);
    name.set("");
    provider.set("openai-compat");
    baseUrl.set("");
    token.set("");
    models.set([]);
    message.set(null);
  };

  const startCreate = (): void => {
    resetForm();
    error.set(null);
    formOpen.set(true);
  };

  const startEdit = (config: ModelConfig): void => {
    formOpen.set(true);
    editingId.set(config.id);
    scope.set(config.scope);
    name.set(config.name);
    provider.set(config.provider || "openai-compat");
    baseUrl.set(config.base_url);
    token.set("");
    models.set(
      config.models.map((model) => ({
        ...model,
        capabilities: { ...model.capabilities },
      })),
    );
    message.set(null);
    error.set(null);
  };

  const patchModel = (
    index: number,
    patch: Partial<ModelConfigModel>,
  ): void => {
    models.update((list) =>
      list.map((model, current) =>
        current === index ? { ...model, ...patch } : model,
      ),
    );
  };

  const patchCapabilities = (
    index: number,
    patch: Partial<ModelCapabilities>,
  ): void => {
    models.update((list) =>
      list.map((model, current) =>
        current === index
          ? { ...model, capabilities: { ...model.capabilities, ...patch } }
          : model,
      ),
    );
  };

  const patchRole = (
    index: number,
    role: "chat" | "embedding" | "speech" | "transcription",
    enabled: boolean,
  ): void => {
    models.update((list) =>
      list.map((model, current) => {
        if (current !== index) return model;
        const roles = new Set<"chat" | "embedding" | "speech" | "transcription">(
          model.roles ?? ["chat"],
        );
        if (enabled) roles.add(role);
        else roles.delete(role);
        const next = [...roles];
        return {
          ...model,
          roles: next,
          embedding_dimension: next.includes("embedding") ? 1536 : null,
        };
      }),
    );
  };

  const addManualModel = (): void => {
    models.update((list) => [
      ...list,
      {
        id: "",
        display_name: "",
        capabilities: conservativeCapabilities(),
      },
    ]);
  };

  const fetchModels = async (): Promise<void> => {
    const url = baseUrl().trim();
    if (!url) {
      error.set("请先填写 Base URL");
      return;
    }
    error.set(null);
    message.set(null);
    fetching.set(true);
    try {
      const fetched = await fetchModelConfigModels({
        base_url: url,
        token: token().trim() || undefined,
        config_id: editingId() ?? undefined,
      });
      const existing = new Map(models().map((model) => [model.id, model]));
      const merged = fetched.map((model) => existing.get(model.id) ?? model);
      for (const model of models()) {
        if (!merged.some((item) => item.id === model.id)) merged.push(model);
      }
      models.set(merged);
      message.set(`已拉取 ${fetched.length} 个模型`);
    } catch (err) {
      error.set(describeError(err));
    } finally {
      fetching.set(false);
    }
  };

  const save = async (): Promise<void> => {
    const configName = name().trim();
    const url = baseUrl().trim();
    if (!configName || !url) {
      error.set("请填写配置名称和 Base URL");
      return;
    }
    if (!editingId() && !token().trim()) {
      error.set("请填写访问 Token");
      return;
    }
    const invalid = models().find(
      (model) => !model.id.trim() || !model.display_name.trim(),
    );
    if (invalid) {
      error.set("每个模型都需要填写模型 ID 和显示名称");
      return;
    }
    error.set(null);
    message.set(null);
    busy.set(true);
    try {
      const input = {
        scope: scope(),
        name: configName,
        provider: provider(),
        base_url: url,
        token: token().trim() || undefined,
        models: models().map((model) => ({
          ...model,
          id: model.id.trim(),
          display_name: model.display_name.trim(),
        })),
      };
      const id = editingId();
      const saved = id
        ? await updateModelConfig(id, input)
        : await createModelConfig(input);
      configs.update((list) =>
        id ? list.map((item) => (item.id === id ? saved : item)) : [saved, ...list],
      );
      resetForm();
      message.set(id ? "模型配置已更新" : "模型配置已创建");
      props.onChanged?.();
    } catch (err) {
      error.set(describeError(err));
    } finally {
      busy.set(false);
    }
  };

  const remove = async (config: ModelConfig): Promise<void> => {
    const result = await AlertDialog.show({
      closeOnBackdropPress: true,
      title: "删除模型配置？",
      description: `“${config.name}” 下的模型将不再出现在模型列表中。`,
      actions: [
        { id: "cancel", label: "取消", role: "cancel" },
        { id: "delete", label: "删除", role: "destructive" },
      ],
    });
    if (result.action !== "delete") return;
    error.set(null);
    try {
      await deleteModelConfig(config.id);
      configs.update((list) => list.filter((item) => item.id !== config.id));
      if (editingId() === config.id) resetForm();
      message.set("模型配置已删除");
      props.onChanged?.();
    } catch (err) {
      error.set(describeError(err));
    }
  };

  const visibleConfigs = (): ModelConfig[] =>
    configs().filter((config) => config.scope === scope());

  return (
    <View class="gap-3 rounded-(--radius) border border-border p-3">
      <View class="flex-row items-center justify-between gap-2">
        <View class="gap-0.5">
          <Text class="text-sm font-semibold text-foreground">模型配置</Text>
          <Text class="text-xs text-muted-foreground">
            通过 Base URL 与 Token 接入团队或个人模型服务
          </Text>
        </View>
        <If when={scope() === "personal" || props.canManageTeam !== false}>
          <Button
            testID="model-config-new"
            onPress={startCreate}
            class="rounded-(--radius) bg-primary px-3 py-1.5 active:bg-primary/90"
          >
            <Text class="text-xs text-primary-foreground">新建配置</Text>
          </Button>
        </If>
      </View>

      <View class="flex-row items-center gap-1 rounded-(--radius) bg-muted/50 p-1">
        <Button
          testID="model-config-scope-team"
          onPress={() => {
            scope.set("team");
            resetForm();
          }}
          class={
            scope() === "team"
              ? "flex-1 items-center rounded-lg bg-background px-3 py-1.5 shadow-sm"
              : "flex-1 items-center rounded-lg px-3 py-1.5 active:bg-background/70"
          }
        >
          <Text class="text-xs font-medium text-foreground">团队模型</Text>
        </Button>
        <Button
          testID="model-config-scope-personal"
          onPress={() => {
            scope.set("personal");
            resetForm();
          }}
          class={
            scope() === "personal"
              ? "flex-1 items-center rounded-lg bg-background px-3 py-1.5 shadow-sm"
              : "flex-1 items-center rounded-lg px-3 py-1.5 active:bg-background/70"
          }
        >
          <Text class="text-xs font-medium text-foreground">个人模型</Text>
        </Button>
      </View>

      <If when={error()}>
        {(value) => (
          <Text testID="model-config-error" class="text-xs text-destructive">
            {value()}
          </Text>
        )}
      </If>
      <If when={message()}>
        {(value) => (
          <Text testID="model-config-message" class="text-xs text-primary">
            {value()}
          </Text>
        )}
      </If>

      <If
        when={
          (scope() === "personal" || props.canManageTeam !== false) &&
          formOpen()
        }
      >
      <View class="gap-2 rounded-(--radius) border border-border bg-muted/20 p-3">
        <Text class="text-sm font-medium text-foreground">
          {editingId() ? "编辑模型配置" : `新建${scope() === "team" ? "团队" : "个人"}模型配置`}
        </Text>
        <Input
          testID="model-config-name"
          value={name()}
          onChange={({ value }) => name.set(value)}
          placeholder="配置名称（如 公司模型网关）"
          style={fieldStyle}
        />
        <Select
          items={providerItems}
          value={provider()}
          onChange={({ value }) => {
            if (typeof value === "string") provider.set(value);
          }}
          accessibilityLabel="模型服务类型"
          popupClass="rounded-xl border border-border bg-popover p-1.5 shadow-lg"
          backdropClass="bg-black/30"
          itemClass="rounded-lg px-2.5 py-2 text-sm text-popover-foreground focus:bg-accent selected:font-medium"
          trigger={
            <View
              testID="model-config-provider"
              class="flex-row items-center justify-between gap-2 rounded-(--radius) border border-input bg-background px-2.5 py-2 active:bg-accent"
            >
              <Text class="text-sm text-foreground">
                {providerItems.find((item) => item.value === provider())?.title ??
                  provider()}
              </Text>
              <UiIcon
                name="chevron-down"
                size={13}
              />
            </View>
          }
        />
        <Input
          testID="model-config-base-url"
          value={baseUrl()}
          onChange={({ value }) => baseUrl.set(value)}
          placeholder="Base URL，例如 https://gateway.example.com/v1"
          autoCapitalize="none"
          autoCorrect={false}
          style={fieldStyle}
        />
        <Input
          testID="model-config-token"
          value={token()}
          onChange={({ value }) => token.set(value)}
          placeholder={
            editingId()
              ? "访问 Token（留空表示保持不变）"
              : "访问 Token"
          }
          masked
          autoCapitalize="none"
          autoCorrect={false}
          style={fieldStyle}
        />
        <View class="flex-row flex-wrap items-center gap-2">
          <Button
            testID="model-config-fetch"
            disabled={fetching()}
            onPress={() => {
              void fetchModels();
            }}
            class="rounded-(--radius) border border-border bg-background px-3 py-2 active:bg-muted disabled:opacity-50"
          >
            <Text class="text-xs text-foreground">
              {fetching() ? "拉取中…" : "一键拉取模型"}
            </Text>
          </Button>
          <Button
            testID="model-config-add-model"
            onPress={addManualModel}
            class="rounded-(--radius) border border-border bg-background px-3 py-2 active:bg-muted"
          >
            <Text class="text-xs text-foreground">手动添加模型</Text>
          </Button>
        </View>

        <If when={models().length === 0}>
          <Text class="text-xs text-muted-foreground">
            暂无模型，点击“一键拉取模型”或手动添加
          </Text>
        </If>
        <Each
          of={models().map((model, index) => ({ model, index }))}
          key={(row) => String(row.index)}
        >
          {(row) => (
            <View class="gap-2 rounded-(--radius) border border-border bg-background p-2.5">
              <View class="flex-row items-center justify-between gap-2">
                <Text class="text-xs font-medium text-foreground">
                  模型 {row().index + 1} · {capabilityLabel(row().model)}
                </Text>
                <Button
                  testID={`model-config-remove-${row().index}`}
                  onPress={() =>
                    models.update((list) =>
                      list.filter((_, index) => index !== row().index),
                    )
                  }
                  class="rounded-(--radius) px-2 py-1 active:bg-destructive/10"
                >
                  <Text class="text-[11px] text-destructive">移除</Text>
                </Button>
              </View>
              <Input
                testID={`model-config-model-id-${row().index}`}
                value={row().model.id}
                onChange={({ value }) => patchModel(row().index, { id: value })}
                placeholder="模型 ID"
                autoCapitalize="none"
                autoCorrect={false}
                style={fieldStyle}
              />
              <Input
                testID={`model-config-model-name-${row().index}`}
                value={row().model.display_name}
                onChange={({ value }) =>
                  patchModel(row().index, { display_name: value })
                }
                placeholder="显示名称"
                style={fieldStyle}
              />
              <View class="flex-row items-center gap-2">
                <View class="flex-1 gap-1">
                  <Text class="text-[11px] text-muted-foreground">上下文窗口</Text>
                  <Input
                    testID={`model-config-context-${row().index}`}
                    value={String(row().model.capabilities.max_context_tokens)}
                    onChange={({ value }) =>
                      patchCapabilities(row().index, {
                        max_context_tokens: parsePositiveInt(value),
                      })
                    }
                    keyboardType="numeric"
                    style={fieldStyle}
                  />
                </View>
                <View class="flex-1 gap-1">
                  <Text class="text-[11px] text-muted-foreground">最大输出</Text>
                  <Input
                    testID={`model-config-output-${row().index}`}
                    value={String(row().model.capabilities.max_output_tokens)}
                    onChange={({ value }) =>
                      patchCapabilities(row().index, {
                        max_output_tokens: parsePositiveInt(value),
                      })
                    }
                    keyboardType="numeric"
                    style={fieldStyle}
                  />
                </View>
              </View>
              <View class="flex-row flex-wrap items-center gap-3">
                <Checkbox
                  testID={`model-config-role-chat-${row().index}`}
                  checked={(row().model.roles ?? ["chat"]).includes("chat")}
                  onChange={({ checked }) =>
                    patchRole(row().index, "chat", checked)
                  }
                  class="flex-row items-center gap-1"
                  indicatorClass="h-4 w-4 items-center justify-center rounded border border-input checked:border-primary checked:bg-primary"
                  indicator={
                    <Text class="text-xs text-primary-foreground">✓</Text>
                  }
                >
                  <Text class="text-xs text-foreground">聊天</Text>
                </Checkbox>
                <Checkbox
                  testID={`model-config-role-embedding-${row().index}`}
                  checked={(row().model.roles ?? ["chat"]).includes("embedding")}
                  onChange={({ checked }) =>
                    patchRole(row().index, "embedding", checked)
                  }
                  class="flex-row items-center gap-1"
                  indicatorClass="h-4 w-4 items-center justify-center rounded border border-input checked:border-primary checked:bg-primary"
                  indicator={
                    <Text class="text-xs text-primary-foreground">✓</Text>
                  }
                >
                  <Text class="text-xs text-foreground">嵌入 · 1536</Text>
                </Checkbox>
                <Checkbox
                  testID={`model-config-role-speech-${row().index}`}
                  checked={(row().model.roles ?? ["chat"]).includes("speech")}
                  onChange={({ checked }) =>
                    patchRole(row().index, "speech", checked)
                  }
                  class="flex-row items-center gap-1"
                  indicatorClass="h-4 w-4 items-center justify-center rounded border border-input checked:border-primary checked:bg-primary"
                  indicator={
                    <Text class="text-xs text-primary-foreground">✓</Text>
                  }
                >
                  <Text class="text-xs text-foreground">语音合成</Text>
                </Checkbox>
                <Checkbox
                  testID={`model-config-role-transcription-${row().index}`}
                  checked={(row().model.roles ?? ["chat"]).includes("transcription")}
                  onChange={({ checked }) =>
                    patchRole(row().index, "transcription", checked)
                  }
                  class="flex-row items-center gap-1"
                  indicatorClass="h-4 w-4 items-center justify-center rounded border border-input checked:border-primary checked:bg-primary"
                  indicator={
                    <Text class="text-xs text-primary-foreground">✓</Text>
                  }
                >
                  <Text class="text-xs text-foreground">语音转写</Text>
                </Checkbox>
                <Checkbox
                  testID={`model-config-vision-${row().index}`}
                  checked={row().model.capabilities.vision}
                  onChange={({ checked }) =>
                    patchCapabilities(row().index, { vision: checked })
                  }
                  class="flex-row items-center gap-1"
                  indicatorClass="h-4 w-4 items-center justify-center rounded border border-input checked:border-primary checked:bg-primary"
                  indicator={
                    <Text class="text-xs text-primary-foreground">✓</Text>
                  }
                >
                  <Text class="text-xs text-foreground">多模态</Text>
                </Checkbox>
                <Checkbox
                  testID={`model-config-tools-${row().index}`}
                  checked={row().model.capabilities.tools}
                  onChange={({ checked }) =>
                    patchCapabilities(row().index, { tools: checked })
                  }
                  class="flex-row items-center gap-1"
                  indicatorClass="h-4 w-4 items-center justify-center rounded border border-input checked:border-primary checked:bg-primary"
                  indicator={
                    <Text class="text-xs text-primary-foreground">✓</Text>
                  }
                >
                  <Text class="text-xs text-foreground">工具调用</Text>
                </Checkbox>
                <Checkbox
                  testID={`model-config-reasoning-${row().index}`}
                  checked={row().model.capabilities.reasoning}
                  onChange={({ checked }) =>
                    patchCapabilities(row().index, { reasoning: checked })
                  }
                  class="flex-row items-center gap-1"
                  indicatorClass="h-4 w-4 items-center justify-center rounded border border-input checked:border-primary checked:bg-primary"
                  indicator={
                    <Text class="text-xs text-primary-foreground">✓</Text>
                  }
                >
                  <Text class="text-xs text-foreground">思考</Text>
                </Checkbox>
              </View>
            </View>
          )}
        </Each>

        <View class="flex-row items-center gap-2">
          <Button
            testID="model-config-save"
            disabled={busy()}
            onPress={() => {
              void save();
            }}
            class="rounded-(--radius) bg-primary px-3 py-2 active:bg-primary/90 disabled:opacity-50"
          >
            <Text class="text-sm text-primary-foreground">
              {editingId() ? "保存修改" : "保存配置"}
            </Text>
          </Button>
          <If when={Boolean(editingId())}>
            <Button
              testID="model-config-cancel"
              onPress={resetForm}
              class="rounded-(--radius) border border-border px-3 py-2 active:bg-muted"
            >
              <Text class="text-sm text-foreground">取消编辑</Text>
            </Button>
          </If>
        </View>
      </View>
      </If>

      <View class="gap-2">
        <Text class="text-sm font-medium text-foreground">
          已保存的{scope() === "team" ? "团队" : "个人"}模型配置
        </Text>
        <If when={visibleConfigs().length === 0}>
          <Text class="text-xs text-muted-foreground">暂无模型配置</Text>
        </If>
        <Each of={visibleConfigs()} key={(config) => config.id}>
          {(config) => (
            <View
              testID={`model-config-row-${config().id}`}
              class="gap-2 rounded-(--radius) border border-border p-3"
            >
              <View class="flex-row items-center justify-between gap-2">
                <View class="min-w-0 flex-1 gap-0.5">
                  <Text class="text-sm font-medium text-foreground">
                    {config().name}
                  </Text>
                  <Text
                    class="text-[11px] text-muted-foreground"
                    style={{ numberOfLines: 1 }}
                  >
                    {config().provider} · {config().base_url}
                  </Text>
                </View>
                <If when={scope() === "personal" || props.canManageTeam !== false}>
                  <View class="flex-row items-center gap-1">
                    <Button
                      testID={`model-config-edit-${config().id}`}
                      onPress={() => startEdit(config())}
                      class="rounded-(--radius) px-2 py-1 active:bg-muted"
                    >
                      <Text class="text-xs text-foreground">编辑</Text>
                    </Button>
                    <Button
                      testID={`model-config-delete-${config().id}`}
                      onPress={() => {
                        void remove(config());
                      }}
                      class="rounded-(--radius) px-2 py-1 active:bg-destructive/10"
                    >
                      <Text class="text-xs text-destructive">删除</Text>
                    </Button>
                  </View>
                </If>
              </View>
              <Text class="text-xs text-muted-foreground">
                {config().models.length} 个模型 · Token 已加密保存
              </Text>
              <View class="flex-row flex-wrap gap-1.5">
                <Each of={config().models} key={(model) => model.id}>
                  {(model) => (
                    <View class="rounded-full border border-border px-2.5 py-1">
                      <Text class="text-[11px] text-foreground">
                        {model().display_name || model().id}
                      </Text>
                      <Text class="text-[10px] text-muted-foreground">
                        {" · "}
                        {capabilityLabel(model())}
                      </Text>
                    </View>
                  )}
                </Each>
              </View>
            </View>
          )}
        </Each>
      </View>
    </View>
  );
}
