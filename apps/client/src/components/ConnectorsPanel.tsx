import { Clipboard, Scroll, openUrl, signal, Text, token, View } from "nsh";
import { AlertDialog, Button, Checkbox, Input, Select } from "nsh/base";
import type { SelectItem } from "nsh/base";

import {
  bindFeishuIdentity,
  createConnector,
  createFeishuBot,
  deleteConnector,
  deleteFeishuBot,
  listAgents,
  listConnectors,
  listFeishuBots,
  rotateConnectorToken,
  startFeishuOAuth,
  triggerConnector,
  updateConnector,
} from "../api";
import type { Agent, FeishuBot, ScheduledTask } from "../api";
import { apiBaseUrl } from "../config";
import { describeError } from "../format";
import { ModelSelect } from "./ModelSelect";
import { UiIcon } from "./UiIcon";

const fieldStyle = {
  paddingHorizontal: 10,
  paddingVertical: 9,
  borderWidth: 1,
  borderColor: token("input"),
  borderRadius: 8,
};

function formatTime(raw?: string | null): string {
  if (!raw) return "尚未触发";
  const parsed = new Date(raw);
  return Number.isNaN(parsed.getTime()) ? raw : parsed.toLocaleString();
}

export function ConnectorsPanel() {
  const connectors = signal<ScheduledTask[]>([]);
  const agents = signal<Agent[]>([]);
  const formOpen = signal(false);
  const editingId = signal<string | null>(null);
  const name = signal("");
  const prompt = signal("");
  const agentId = signal("");
  const model = signal("");
  const enabled = signal(true);
  const message = signal<string | null>(null);
  const error = signal<string | null>(null);
  const busy = signal(false);
  const webhookLink = signal<{ connectorId: string; url: string } | null>(null);
  const feishuBots = signal<FeishuBot[]>([]);
  const feishuOpen = signal(false);
  const feishuName = signal("");
  const feishuAppId = signal("");
  const feishuAppSecret = signal("");
  const feishuAgentId = signal("");
  const feishuOpenId = signal("");

  const load = async (): Promise<void> => {
    try {
      const [connectorRows, agentRows, botRows] = await Promise.all([
        listConnectors(),
        listAgents().catch(() => []),
        listFeishuBots().catch(() => []),
      ]);
      connectors.set(connectorRows);
      agents.set(agentRows);
      feishuBots.set(botRows);
    } catch (err) {
      error.set(describeError(err));
    }
  };
  void load();

  const agentItems = (): SelectItem[] => [
    { value: "", title: "默认助手" },
    ...agents().map((agent) => ({
      value: agent.id,
      title: agent.name,
    })),
  ];

  const agentLabel = (id?: string | null): string => {
    if (!id) return "默认助手";
    return agents().find((agent) => agent.id === id)?.name ?? `Agent ${id}`;
  };

  const resetForm = (): void => {
    formOpen.set(false);
    editingId.set(null);
    name.set("");
    prompt.set("");
    agentId.set("");
    model.set("");
    enabled.set(true);
    error.set(null);
  };

  const startCreate = (): void => {
    resetForm();
    message.set(null);
    formOpen.set(true);
  };

  const startEdit = (connector: ScheduledTask): void => {
    resetForm();
    message.set(null);
    editingId.set(connector.id);
    name.set(connector.name);
    prompt.set(connector.prompt);
    agentId.set(connector.agent_id ?? "");
    model.set(connector.model ?? "");
    enabled.set(connector.enabled);
    formOpen.set(true);
  };

  const save = async (): Promise<void> => {
    const connectorName = name().trim();
    const template = prompt().trim();
    if (!connectorName || !template) {
      error.set("请填写连接器名称和触发提示词");
      return;
    }
    error.set(null);
    message.set(null);
    busy.set(true);
    try {
      const input = {
        name: connectorName,
        prompt: template,
        agent_id: agentId().trim() || null,
        model: model().trim() || null,
        enabled: enabled(),
      };
      const id = editingId();
      if (id) {
        const updated = await updateConnector(id, input);
        connectors.update((rows) =>
          rows.map((row) => (row.id === id ? updated : row)),
        );
        resetForm();
        message.set("连接器已更新");
      } else {
        const created = await createConnector(input);
        connectors.update((rows) => [created.connector, ...rows]);
        webhookLink.set({
          connectorId: created.connector.id,
          url: `${apiBaseUrl().replace(/\/+$/, "")}${created.webhook.path}`,
        });
        resetForm();
        message.set("连接器已创建，请保存 Webhook URL");
      }
    } catch (err) {
      error.set(describeError(err));
    } finally {
      busy.set(false);
    }
  };

  const saveFeishu = async (): Promise<void> => {
    if (!feishuName().trim() || !feishuAppId().trim() || !feishuAppSecret().trim()) {
      error.set("请填写机器人名称、App ID 和 App Secret");
      return;
    }
    busy.set(true);
    error.set(null);
    message.set(null);
    try {
      const bot = await createFeishuBot({
        name: feishuName().trim(),
        app_id: feishuAppId().trim(),
        app_secret: feishuAppSecret().trim(),
        agent_id: feishuAgentId().trim() || null,
        allowed_modes: ["request", "approve_for_me"],
      });
      feishuBots.update((rows) => [bot, ...rows]);
      feishuAppSecret.set("");
      feishuName.set("");
      feishuAppId.set("");
      feishuOpen.set(false);
      message.set("飞书机器人已绑定，将通过长连接接收私聊和群内 @ 消息");
    } catch (err) {
      error.set(describeError(err));
    } finally {
      busy.set(false);
    }
  };

  const toggle = async (connector: ScheduledTask): Promise<void> => {
    error.set(null);
    try {
      const updated = await updateConnector(connector.id, {
        enabled: !connector.enabled,
      });
      connectors.update((rows) =>
        rows.map((row) => (row.id === updated.id ? updated : row)),
      );
    } catch (err) {
      error.set(describeError(err));
    }
  };

  const rotate = async (connector: ScheduledTask): Promise<void> => {
    error.set(null);
    busy.set(true);
    try {
      const rotated = await rotateConnectorToken(connector.id);
      webhookLink.set({
        connectorId: connector.id,
        url: `${apiBaseUrl().replace(/\/+$/, "")}${rotated.path}`,
      });
      connectors.update((rows) =>
        rows.map((row) =>
          row.id === connector.id
            ? {
                ...row,
                webhook_configured: true,
                webhook_last_triggered_at:
                  rotated.webhook.last_triggered_at ??
                  row.webhook_last_triggered_at,
              }
            : row,
        ),
      );
      message.set("Webhook URL 已轮换，旧地址立即失效");
    } catch (err) {
      error.set(describeError(err));
    } finally {
      busy.set(false);
    }
  };

  const trigger = async (connector: ScheduledTask): Promise<void> => {
    error.set(null);
    message.set(null);
    busy.set(true);
    try {
      const triggered = await triggerConnector(connector.id);
      connectors.update((rows) =>
        rows.map((row) => (row.id === triggered.id ? triggered : row)),
      );
      message.set(`已触发连接器“${connector.name}”`);
    } catch (err) {
      error.set(describeError(err));
    } finally {
      busy.set(false);
    }
  };

  const remove = async (connector: ScheduledTask): Promise<void> => {
    const result = await AlertDialog.show({
      closeOnBackdropPress: true,
      title: "删除连接器？",
      description: `“${connector.name}”的 Webhook 地址将立即失效。`,
      actions: [
        { id: "cancel", label: "取消", role: "cancel" },
        { id: "delete", label: "删除", role: "destructive" },
      ],
    });
    if (result.action !== "delete") return;
    error.set(null);
    try {
      await deleteConnector(connector.id);
      connectors.update((rows) => rows.filter((row) => row.id !== connector.id));
      if (webhookLink()?.connectorId === connector.id) webhookLink.set(null);
    } catch (err) {
      error.set(describeError(err));
    }
  };

  const copyWebhook = async (): Promise<void> => {
    const link = webhookLink();
    if (!link) return;
    try {
      const result = await Clipboard.writeText(link.url);
      message.set(result === "failed" ? "复制失败" : "Webhook URL 已复制");
    } catch (err) {
      error.set(describeError(err));
    }
  };

  return (
    <Scroll
      testID="connectors-panel"
      style={{ flex: 1 }}
      contentStyle={{ padding: 20, gap: 16 }}
    >
      <View class="flex-row items-center justify-between gap-3">
        <View class="gap-0.5">
          <Text class="text-base font-semibold text-foreground">连接器</Text>
          <Text class="text-xs text-muted-foreground">
            用自定义 Webhook 数据源触发指定 Agent；请求体 JSON 会注入提示词。
          </Text>
        </View>
        <Button
          testID="connector-new"
          onPress={startCreate}
          class="rounded-(--radius) bg-primary px-3 py-2 active:bg-primary/90"
        >
          <Text class="text-sm text-primary-foreground">新建连接器</Text>
        </Button>
      </View>

      <If when={message()}>
        {(text) => (
          <Text testID="connector-message" class="text-xs text-primary">
            {text()}
          </Text>
        )}
      </If>
      <If when={error()}>
        {(text) => (
          <Text testID="connector-error" class="text-xs text-destructive">
            {text()}
          </Text>
        )}
      </If>

      <View testID="feishu-connectors" class="gap-3 rounded-(--radius) border border-border p-3">
        <View class="flex-row flex-wrap items-center justify-between gap-2">
          <View class="min-w-0 flex-1 gap-0.5">
            <Text class="text-sm font-semibold text-foreground">飞书机器人</Text>
            <Text class="text-xs text-muted-foreground">
              通过长连接接收私聊和群内 @ 消息，运行只使用本机沙箱
            </Text>
          </View>
          <Button
            testID="feishu-bot-new"
            onPress={() => feishuOpen.update((open) => !open)}
            class="rounded-(--radius) border border-border px-3 py-2 active:bg-muted"
          >
            <Text class="text-sm text-foreground">绑定机器人</Text>
          </Button>
        </View>
        <If when={feishuOpen()}>
          <View class="gap-2 rounded-(--radius) bg-muted/50 p-3">
            <Input
              testID="feishu-bot-name"
              value={feishuName()}
              onChange={({ value }) => feishuName.set(value)}
              placeholder="机器人名称"
              style={fieldStyle}
            />
            <Input
              testID="feishu-app-id"
              value={feishuAppId()}
              onChange={({ value }) => feishuAppId.set(value)}
              placeholder="飞书 App ID"
              autoCapitalize="none"
              autoCorrect={false}
              style={fieldStyle}
            />
            <Input
              testID="feishu-app-secret"
              value={feishuAppSecret()}
              onChange={({ value }) => feishuAppSecret.set(value)}
              placeholder="App Secret（保存后不再显示）"
              masked
              autoCapitalize="none"
              autoCorrect={false}
              style={fieldStyle}
            />
            <Select
              items={agentItems()}
              value={feishuAgentId()}
              onChange={({ value }) => {
                if (typeof value === "string") feishuAgentId.set(value);
              }}
              accessibilityLabel="飞书机器人 Agent"
              trigger={
                <View class="flex-row items-center justify-between rounded-(--radius) border border-input bg-background px-2.5 py-2">
                  <Text class="text-sm text-foreground">{agentLabel(feishuAgentId())}</Text>
                  <UiIcon name="chevron-down" size={13} color={token("muted-foreground")} />
                </View>
              }
            />
            <Button
              testID="feishu-bot-save"
              disabled={busy()}
              onPress={() => {
                void saveFeishu();
              }}
              class="items-center rounded-(--radius) bg-primary px-3 py-2 disabled:opacity-50"
            >
              <Text class="text-sm text-primary-foreground">保存绑定</Text>
            </Button>
          </View>
        </If>
        <If when={feishuBots().length === 0}>
          <Text class="text-xs text-muted-foreground">尚未绑定飞书机器人</Text>
        </If>
        <Each of={feishuBots()} key={(bot) => bot.id}>
          {(bot) => (
            <View testID={`feishu-bot-${bot().id}`} class="flex-row flex-wrap items-center gap-2 rounded-(--radius) border border-border px-3 py-2">
              <View class="min-w-0 flex-1 gap-0.5">
                <Text class="text-sm font-medium text-foreground">{bot().app_id}</Text>
                <Text class="text-xs text-muted-foreground">
                  {agentLabel(bot().agent_id)} · 请求批准 / 帮我批准
                </Text>
              </View>
              <Button
                onPress={() => {
                  void deleteFeishuBot(bot().id).then(() => {
                    feishuBots.update((rows) => rows.filter((row) => row.id !== bot().id));
                  }).catch((err) => error.set(describeError(err)));
                }}
                class="rounded-(--radius) px-2 py-1 active:bg-muted"
              >
                <Text class="text-xs text-destructive">解绑</Text>
              </Button>
              <View class="w-full flex-row flex-wrap gap-2 border-t border-border pt-2">
                <Button
                  testID={`feishu-bind-oauth-${bot().id}`}
                  onPress={() => {
                    void startFeishuOAuth(bot().id)
                      .then((started) => openUrl(started.authorization_url))
                      .catch((err) => error.set(describeError(err)));
                  }}
                  class="rounded-(--radius) bg-primary px-3 py-2 active:bg-primary/90"
                >
                  <Text class="text-xs text-primary-foreground">通过飞书授权绑定</Text>
                </Button>
                <View class="min-w-56 flex-1">
                  <Input
                    testID={`feishu-bind-open-id-${bot().id}`}
                    value={feishuOpenId()}
                    onChange={({ value }) => feishuOpenId.set(value)}
                    placeholder="飞书 OAuth 返回的 open_id"
                    style={fieldStyle}
                  />
                </View>
                <Button
                  testID={`feishu-bind-${bot().id}`}
                  disabled={!feishuOpenId().trim()}
                  onPress={() => {
                    void bindFeishuIdentity(bot().id, feishuOpenId().trim())
                      .then(() => {
                        feishuOpenId.set("");
                        message.set("当前账号已绑定到该机器人");
                      })
                      .catch((err) => error.set(describeError(err)));
                  }}
                  class="rounded-(--radius) border border-border px-3 py-2 active:bg-muted disabled:opacity-50"
                >
                  <Text class="text-xs text-foreground">绑定当前账号</Text>
                </Button>
              </View>
            </View>
          )}
        </Each>
      </View>

      <If when={webhookLink()}>
        {(link) => (
          <View class="gap-2 rounded-(--radius) border border-primary/30 bg-primary/5 p-3">
            <Text class="text-xs font-medium text-foreground">
              连接器 Webhook URL（仅本次显示完整地址）
            </Text>
            <Text testID="connector-webhook-url" class="text-xs text-muted-foreground">
              {link().url}
            </Text>
            <View class="flex-row gap-2">
              <Button
                testID="connector-webhook-copy"
                onPress={() => { void copyWebhook(); }}
                class="rounded-(--radius) bg-primary px-3 py-1.5 active:bg-primary/90"
              >
                <Text class="text-xs text-primary-foreground">复制 URL</Text>
              </Button>
              <Button
                testID="connector-webhook-dismiss"
                onPress={() => webhookLink.set(null)}
                class="rounded-(--radius) border border-border px-3 py-1.5 active:bg-muted"
              >
                <Text class="text-xs text-foreground">收起</Text>
              </Button>
            </View>
          </View>
        )}
      </If>

      <If when={formOpen()}>
        <View class="gap-2 rounded-(--radius) border border-border bg-muted/20 p-3">
          <Text class="text-sm font-medium text-foreground">
            {editingId() ? "编辑连接器" : "新建连接器"}
          </Text>
          <Input
            testID="connector-name-input"
            value={name()}
            onChange={({ value }) => name.set(value)}
            placeholder="连接器名称，如 GitHub Issue 通知"
            style={fieldStyle}
          />
          <View class="gap-1">
            <Text class="text-xs text-muted-foreground">触发 Agent</Text>
            <Select
              items={agentItems()}
              value={agentId()}
              onChange={({ value }) => {
                if (typeof value === "string") agentId.set(value);
              }}
              accessibilityLabel="触发 Agent"
              popupClass="rounded-xl border border-border bg-popover p-1.5 shadow-lg"
              backdropClass="bg-black/30"
              itemClass="rounded-lg px-2.5 py-2 text-sm text-popover-foreground focus:bg-accent selected:font-medium"
              trigger={
                <View
                  testID="connector-agent-select"
                  class="flex-row items-center justify-between gap-2 rounded-(--radius) border border-input bg-background px-2.5 py-2 active:bg-accent"
                >
                  <Text
                    class="min-w-0 flex-1 text-sm text-foreground"
                    style={{ numberOfLines: 1 }}
                  >
                    {agentLabel(agentId())}
                  </Text>
                  <UiIcon
                    name="chevron-down"
                    size={13}
                    color={token("muted-foreground")}
                  />
                </View>
              }
            />
          </View>
          <View class="gap-1">
            <Text class="text-xs text-muted-foreground">模型（可选）</Text>
            <ModelSelect
              testID="connector-model-select"
              value={model}
              onChange={(value) => model.set(value)}
              allowEmpty
              emptyLabel="跟随 Agent / 空间默认模型"
              accessibilityLabel="连接器模型"
            />
          </View>
          <Input
            testID="connector-prompt-input"
            value={prompt()}
            onChange={({ value }) => prompt.set(value)}
            placeholder="触发提示词，可用 {{payload}} 插入数据源 JSON"
            multiline
            style={{ ...fieldStyle, minHeight: 110 }}
          />
          <Checkbox
            testID="connector-enabled"
            checked={enabled()}
            onChange={({ checked }) => enabled.set(checked)}
            class="flex-row items-center gap-2 py-1"
            indicatorClass="h-4 w-4 items-center justify-center rounded border border-input checked:border-primary checked:bg-primary"
            indicator={<Text class="text-xs text-primary-foreground">✓</Text>}
          >
            <Text class="text-sm text-foreground">启用此连接器</Text>
          </Checkbox>
          <View class="flex-row justify-end gap-2">
            <Button
              testID="connector-cancel"
              onPress={resetForm}
              class="rounded-(--radius) border border-border px-3 py-2 active:bg-muted"
            >
              <Text class="text-sm text-foreground">取消</Text>
            </Button>
            <Button
              testID="connector-save"
              disabled={busy()}
              onPress={() => { void save(); }}
              class="rounded-(--radius) bg-primary px-3 py-2 active:bg-primary/90 disabled:opacity-50"
            >
              <Text class="text-sm text-primary-foreground">
                {busy() ? "保存中…" : "保存连接器"}
              </Text>
            </Button>
          </View>
        </View>
      </If>

      <If
        when={connectors().length === 0}
        else={
          <View class="gap-2">
            <Each of={connectors()} key={(connector) => connector.id}>
              {(connector) => (
                <View
                  testID={`connector-row-${connector().id}`}
                  class="gap-2 rounded-(--radius) border border-border p-3"
                >
                  <View class="flex-row items-center justify-between gap-2">
                    <View class="min-w-0 flex-1 gap-0.5">
                      <Text class="text-sm font-medium text-foreground">
                        {connector().name}
                      </Text>
                      <Text class="text-[11px] text-muted-foreground">
                        Webhook 数据源 ·{" "}
                        {agentLabel(connector().agent_id)}
                        {connector().enabled ? "" : " · 已停用"}
                      </Text>
                    </View>
                    <Button
                      testID={`connector-toggle-${connector().id}`}
                      disabled={busy()}
                      onPress={() => { void toggle(connector()); }}
                      class="rounded-(--radius) px-2 py-1 active:bg-muted disabled:opacity-50"
                    >
                      <Text class="text-xs text-primary">
                        {connector().enabled ? "停用" : "启用"}
                      </Text>
                    </Button>
                  </View>
                  <Text
                    class="text-xs text-muted-foreground"
                    style={{ numberOfLines: 2 }}
                  >
                    {connector().prompt}
                  </Text>
                  <Text
                    testID={`connector-webhook-status-${connector().id}`}
                    class="text-[11px] text-muted-foreground"
                  >
                    Webhook：{connector().webhook_configured ? "已配置" : "未配置"}
                    {connector().webhook_last_triggered_at
                      ? ` · 最近触发 ${formatTime(connector().webhook_last_triggered_at)}`
                      : ""}
                  </Text>
                  <View class="flex-row flex-wrap items-center gap-1">
                    <Button
                      testID={`connector-trigger-${connector().id}`}
                      disabled={busy() || !connector().enabled}
                      onPress={() => { void trigger(connector()); }}
                      class="rounded-(--radius) bg-primary/10 px-2 py-1 active:bg-primary/20 disabled:opacity-50"
                    >
                      <Text class="text-xs text-primary">立即触发</Text>
                    </Button>
                    <Button
                      testID={`connector-rotate-${connector().id}`}
                      disabled={busy()}
                      onPress={() => { void rotate(connector()); }}
                      class="rounded-(--radius) bg-primary/10 px-2 py-1 active:bg-primary/20 disabled:opacity-50"
                    >
                      <Text class="text-xs text-primary">轮换 URL</Text>
                    </Button>
                    <Button
                      testID={`connector-edit-${connector().id}`}
                      onPress={() => startEdit(connector())}
                      class="rounded-(--radius) px-2 py-1 active:bg-muted"
                    >
                      <Text class="text-xs text-foreground">编辑</Text>
                    </Button>
                    <Button
                      testID={`connector-delete-${connector().id}`}
                      onPress={() => { void remove(connector()); }}
                      class="rounded-(--radius) px-2 py-1 active:bg-muted"
                    >
                      <Text class="text-xs text-destructive">删除</Text>
                    </Button>
                  </View>
                </View>
              )}
            </Each>
          </View>
        }
      >
        <View class="items-start gap-2 rounded-(--radius) border border-dashed border-border p-4">
          <Text class="text-sm text-foreground">还没有连接器</Text>
          <Text class="text-xs text-muted-foreground">
            创建一个 Webhook 连接器，即可让外部数据源触发 Agent。
          </Text>
          <Button
            testID="connector-empty-create"
            onPress={startCreate}
            class="rounded-(--radius) bg-primary px-3 py-1.5 active:bg-primary/90"
          >
            <Text class="text-xs text-primary-foreground">新建连接器</Text>
          </Button>
        </View>
      </If>
    </Scroll>
  );
}
