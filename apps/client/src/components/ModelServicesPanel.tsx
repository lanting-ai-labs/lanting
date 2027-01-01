import { signal, Text, token, View } from "nsh";
import { Button, Input } from "nsh/base";

import {
  createModelService,
  deleteModelService,
  getPlatformStatus,
  listModelServices,
} from "../api";
import type { ModelService, ModelServiceScope } from "../api";
import { describeError } from "../format";
import { UiIcon } from "./UiIcon";

const fieldStyle = {
  paddingHorizontal: 10,
  paddingVertical: 9,
  borderWidth: 1,
  borderColor: token("input"),
  borderRadius: 8,
};

const scopeLabels: Record<ModelServiceScope, string> = {
  personal: "个人",
  team: "团队",
  platform: "平台",
};

export function ModelServicesPanel(
  props: { onChanged?: () => void; onUnavailable?: () => void } = {},
) {
  const services = signal<ModelService[]>([]);
  const filter = signal<ModelServiceScope | "">("");
  const platformAdmin = signal(false);
  const creating = signal(false);
  const scope = signal<ModelServiceScope>("team");
  const name = signal("");
  const provider = signal("openai-compat");
  const baseUrl = signal("");
  const apiKey = signal("");
  const modelIds = signal("");
  const busy = signal(false);
  const message = signal<string | null>(null);
  const error = signal<string | null>(null);

  const load = async (): Promise<void> => {
    error.set(null);
    try {
      const [rows, status] = await Promise.all([
        listModelServices(),
        getPlatformStatus().catch(() => ({ is_platform_admin: false })),
      ]);
      services.set(rows);
      platformAdmin.set(status.is_platform_admin);
    } catch (err) {
      error.set(describeError(err));
      props.onUnavailable?.();
    }
  };

  const visible = (): ModelService[] =>
    services().filter((service) => !filter() || service.scope === filter());

  const save = async (): Promise<void> => {
    const serviceName = name().trim();
    const secret = apiKey().trim();
    const models = modelIds()
      .split(/[,\n]/)
      .map((id) => id.trim())
      .filter(Boolean);
    if (!serviceName || !secret || models.length === 0) {
      error.set("请填写服务名称、凭据和至少一个模型");
      return;
    }
    busy.set(true);
    error.set(null);
    message.set(null);
    try {
      const created = await createModelService({
        scope: scope(),
        name: serviceName,
        provider: provider().trim() || "openai-compat",
        base_url: baseUrl().trim(),
        api_key: secret,
        models: models.map((id) => ({
          id,
          display_name: id,
          capabilities: {
            tools: true,
            vision: false,
            reasoning: false,
            prompt_cache: false,
            max_context_tokens: 128_000,
            max_output_tokens: 16_384,
          },
        })),
      });
      apiKey.set("");
      name.set("");
      modelIds.set("");
      creating.set(false);
      services.update((rows) => [created, ...rows]);
      message.set("模型服务已保存；凭据不会再次显示");
      props.onChanged?.();
    } catch (err) {
      error.set(describeError(err));
    } finally {
      busy.set(false);
    }
  };

  const remove = async (service: ModelService): Promise<void> => {
    busy.set(true);
    try {
      await deleteModelService(service.id);
      services.update((rows) => rows.filter((row) => row.id !== service.id));
      message.set(`已停用 ${service.name}`);
      props.onChanged?.();
    } catch (err) {
      error.set(describeError(err));
    } finally {
      busy.set(false);
    }
  };

  void load();

  return (
    <View testID="model-services-panel" class="gap-3 rounded-(--radius) border border-border p-3">
      <View class="flex-row flex-wrap items-center justify-between gap-2">
        <View class="min-w-0 flex-1 gap-0.5">
          <Text class="text-sm font-semibold text-foreground">模型服务</Text>
          <Text class="text-xs text-muted-foreground">
            统一管理平台、团队和个人服务，凭据仅加密保存
          </Text>
        </View>
        <Button
          testID="model-service-new"
          onPress={() => {
            creating.update((open) => !open);
            error.set(null);
          }}
          class="flex-row items-center gap-1.5 rounded-(--radius) bg-primary px-3 py-2 active:bg-primary/90"
        >
          <UiIcon name="plus" size={14} color={token("primary-foreground")} />
          <Text class="text-sm text-primary-foreground">新建服务</Text>
        </Button>
      </View>

      <View class="flex-row flex-wrap items-center gap-1.5">
        {(["", "personal", "team", "platform"] as const).map((value) => (
          <Button
            testID={`model-service-filter-${value || "all"}`}
            onPress={() => filter.set(value)}
            class={
              filter() === value
                ? "rounded-[6px] bg-primary/10 px-2.5 py-1.5"
                : "rounded-[6px] border border-border px-2.5 py-1.5 active:bg-muted"
            }
          >
            <Text class="text-xs text-foreground">
              {value ? scopeLabels[value] : "全部"}
            </Text>
          </Button>
        ))}
      </View>

      <If when={creating()}>
        <View testID="model-service-form" class="gap-2 rounded-(--radius) bg-muted/50 p-3">
          <View class="flex-row flex-wrap gap-1.5">
            {(["personal", "team", "platform"] as const)
              .filter((value) => value !== "platform" || platformAdmin())
              .map((value) => (
                <Button
                  testID={`model-service-scope-${value}`}
                  onPress={() => scope.set(value)}
                  class={
                    scope() === value
                      ? "rounded-[6px] bg-primary px-3 py-1.5"
                      : "rounded-[6px] border border-border px-3 py-1.5"
                  }
                >
                  <Text
                    class={
                      scope() === value
                        ? "text-xs text-primary-foreground"
                        : "text-xs text-foreground"
                    }
                  >
                    {scopeLabels[value]}
                  </Text>
                </Button>
              ))}
          </View>
          <Input
            testID="model-service-name"
            value={name()}
            onChange={({ value }) => name.set(value)}
            placeholder="服务名称"
            style={fieldStyle}
          />
          <Input
            testID="model-service-provider"
            value={provider()}
            onChange={({ value }) => provider.set(value)}
            placeholder="提供方，如 openai-compat"
            style={fieldStyle}
          />
          <Input
            testID="model-service-base-url"
            value={baseUrl()}
            onChange={({ value }) => baseUrl.set(value)}
            placeholder="Base URL"
            autoCapitalize="none"
            autoCorrect={false}
            style={fieldStyle}
          />
          <Input
            testID="model-service-api-key"
            value={apiKey()}
            onChange={({ value }) => apiKey.set(value)}
            placeholder="API key，保存后不再显示"
            masked
            autoCapitalize="none"
            autoCorrect={false}
            style={fieldStyle}
          />
          <Input
            testID="model-service-models"
            value={modelIds()}
            onChange={({ value }) => modelIds.set(value)}
            placeholder="模型 ID，用逗号分隔"
            style={fieldStyle}
          />
          <View class="flex-row justify-end gap-2">
            <Button
              onPress={() => {
                apiKey.set("");
                creating.set(false);
              }}
              class="rounded-(--radius) px-3 py-2 active:bg-muted"
            >
              <Text class="text-sm text-foreground">取消</Text>
            </Button>
            <Button
              testID="model-service-save"
              disabled={busy()}
              onPress={() => {
                void save();
              }}
              class="rounded-(--radius) bg-primary px-3 py-2 active:bg-primary/90 disabled:opacity-50"
            >
              <Text class="text-sm text-primary-foreground">保存服务</Text>
            </Button>
          </View>
        </View>
      </If>

      <If when={message()}>
        {(text) => <Text class="text-xs text-primary">{text()}</Text>}
      </If>
      <If when={error()}>
        {(text) => <Text class="text-xs text-destructive">{text()}</Text>}
      </If>

      <If when={visible().length === 0}>
        <Text class="text-sm text-muted-foreground">暂无模型服务</Text>
      </If>
      <Each of={visible()} key={(service) => service.id}>
        {(service) => (
          <View
            testID={`model-service-row-${service().id}`}
            class="flex-row flex-wrap items-center gap-3 rounded-(--radius) border border-border px-3 py-2.5"
          >
            <View class="min-w-0 flex-1 gap-0.5">
              <View class="flex-row flex-wrap items-center gap-2">
                <Text class="text-sm font-medium text-foreground">{service().name}</Text>
                <Text class="rounded-full bg-muted px-2 py-0.5 text-[11px] text-muted-foreground">
                  {scopeLabels[service().scope]}
                </Text>
              </View>
              <Text class="text-xs text-muted-foreground">
                {service().provider} · {service().models.length} 个模型
              </Text>
            </View>
            <If when={service().can_manage}>
              <Button
                testID={`model-service-delete-${service().id}`}
                disabled={busy()}
                onPress={() => {
                  void remove(service());
                }}
                class="rounded-(--radius) px-2 py-1 active:bg-muted"
              >
                <Text class="text-xs text-destructive">停用</Text>
              </Button>
            </If>
          </View>
        )}
      </Each>
    </View>
  );
}
