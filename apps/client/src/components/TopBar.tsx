import { Text, View } from "nsh";
import type { Accessor } from "nsh";
import { Button, Select } from "nsh/base";
import type { SelectItem } from "nsh/base";

import type { Agent, Membership, ModelInfo, ReasoningEffort, UsageSummary } from "../api";
import { modelKey } from "../format";
import type { StoredAccount } from "../vault";

export interface TopBarProps {
  models: Accessor<ModelInfo[]>;
  agents: Accessor<Agent[]>;
  spaces: Accessor<Membership[]>;
  activeSpace: Accessor<string | null>;
  selectedModel: Accessor<string | null>;
  fallbackModel?: Accessor<string | null>;
  selectedAgent: Accessor<string | null>;
  reasoningEffort: Accessor<ReasoningEffort | null>;
  usage: Accessor<UsageSummary | null>;
  accounts: Accessor<StoredAccount[]>;
  activeAccountId: Accessor<string | null>;
  unreadNotifications: Accessor<number>;
  narrow: Accessor<boolean>;
  onSelectModel: (value: string | null) => void;
  onSelectAgent: (value: string | null) => void;
  onSelectReasoning: (value: ReasoningEffort | null) => void;
  onSelectSpace: (value: string) => void;
  onOpenPulse: () => void;
  onOpenActivity: () => void;
  onOpenNotifications: () => void;
  onOpenSettings: () => void;
  onSwitchAccount: (userId: string) => void;
  onAddAccount: () => void;
}

function usageText(usage: UsageSummary | null): string {
  if (!usage) return "用量：—";
  return `用量：${usage.input_tokens} in / ${usage.output_tokens} out · ${usage.runs} runs`;
}

export function TopBar(props: TopBarProps) {
  const effectiveModel = (): string | null =>
    props.selectedModel() ?? props.fallbackModel?.() ?? null;
  const modelItems = (): SelectItem[] =>
    props.models().map((model) => ({
      value: modelKey(model),
      title: model.display_name,
      group: model.provider,
    }));

  const selectedTitle = (): string => {
    const key = effectiveModel();
    if (!key) return "选择模型";
    const found = props.models().find((model) => modelKey(model) === key);
    return found ? found.display_name : key;
  };
  const spaceItems = (): SelectItem[] =>
    props.spaces().map((space) => ({
      value: space.space_id,
      title: `${space.space_name} · ${space.role}`,
    }));
  const activeSpaceTitle = (): string =>
    props.spaces().find((space) => space.space_id === props.activeSpace())?.space_name ??
    "选择空间";
  const agentItems = (): SelectItem[] => [
    { value: "", title: "通用助手" },
    ...props.agents().map((agent) => ({
      value: agent.id,
      title: agent.enabled ? agent.name : `${agent.name}（已停用）`,
    })),
  ];
  const accountItems = (): SelectItem[] => [
    ...props.accounts().map((account) => ({
      value: account.user_id,
      title: `${account.display_name || account.email} · ${account.email}`,
    })),
    { value: "__add__", title: "添加账号…" },
  ];
  const activeAccountTitle = (): string => {
    const id = props.activeAccountId();
    const account = props.accounts().find((item) => item.user_id === id);
    if (!account) return "添加账号";
    return account.display_name || account.email;
  };
  const selectedAgentTitle = (): string => {
    const id = props.selectedAgent();
    if (!id) return "通用助手";
    return props.agents().find((agent) => agent.id === id)?.name ?? "通用助手";
  };
  const reasoningSupported = (): boolean => {
    const key = effectiveModel();
    if (!key) return false;
    const found = props.models().find((model) => modelKey(model) === key);
    return Boolean(found?.capabilities.reasoning);
  };
  const reasoningItems = (): SelectItem[] => [
    { value: "", title: "默认推理" },
    { value: "minimal", title: "极低" },
    { value: "low", title: "低" },
    { value: "medium", title: "中" },
    { value: "high", title: "高" },
  ];
  const reasoningTitle = (): string => {
    const effort = props.reasoningEffort();
    if (!effort) return "默认推理";
    return reasoningItems().find((item) => item.value === effort)?.title ?? effort;
  };

  return (
    <View class="border-b border-border bg-background">
    <View class="flex-row items-center gap-2 px-3 py-2">
      <View class="w-40">
        <Select
          testID="space-select"
          items={spaceItems()}
          value={props.activeSpace()}
          onChange={({ value }) => {
            if (typeof value === "string" && value) props.onSelectSpace(value);
          }}
          accessibilityLabel="空间"
          trigger={
            <View class="flex-row items-center justify-between gap-2 rounded-(--radius) border border-input bg-background px-2 py-1.5 active:bg-accent">
              <Text class="text-sm text-foreground" style={{ numberOfLines: 1 }}>
                {activeSpaceTitle()}
              </Text>
              <Text class="text-xs text-muted-foreground">▾</Text>
            </View>
          }
        />
      </View>
      <View class="flex-1">
        <Select
          testID="model-select"
          items={modelItems()}
          value={props.selectedModel()}
          onChange={({ value }) => props.onSelectModel(value)}
          accessibilityLabel="模型"
          popupClass="rounded-(--radius) border border-border bg-popover p-1 shadow-md"
          backdropClass="bg-black/30"
          groupClass="px-2 pb-1 pt-2 text-xs font-medium text-muted-foreground"
          itemClass="rounded-(--radius) px-2 py-1.5 text-sm text-popover-foreground focus:bg-accent selected:font-medium"
          trigger={
            <View
              testID="model-trigger"
              class="flex-row items-center justify-between gap-2 rounded-(--radius) border border-input bg-background px-2 py-1.5 active:bg-accent"
            >
              <Text class="text-sm text-foreground" style={{ numberOfLines: 1 }}>
                {selectedTitle()}
              </Text>
              <Text class="text-xs text-muted-foreground">▾</Text>
            </View>
          }
        />
      </View>

      <View
        testID="usage-badge"
        class="rounded-(--radius) border border-border bg-muted/40 px-2 py-1"
      >
        <Text class="text-xs text-muted-foreground" style={{ numberOfLines: 1 }}>
          {usageText(props.usage())}
        </Text>
      </View>

      <If when={!props.narrow()}>
        <Button
          testID="activity-button"
          onPress={props.onOpenActivity}
          class="rounded-(--radius) border border-border px-2 py-1.5 active:bg-muted"
        >
          <Text class="text-sm text-foreground">活动</Text>
        </Button>
        <Button
          testID="notifications-button"
          onPress={props.onOpenNotifications}
          class="rounded-(--radius) border border-border px-2 py-1.5 active:bg-muted"
        >
          <Text class="text-sm text-foreground">
            通知{props.unreadNotifications() > 0 ? ` (${props.unreadNotifications()})` : ""}
          </Text>
        </Button>
        <Button
          testID="pulse-button"
          onPress={props.onOpenPulse}
          class="rounded-(--radius) border border-border px-2 py-1.5 active:bg-muted"
        >
          <Text class="text-sm text-foreground">Pulse</Text>
        </Button>
        <Button
          testID="settings-button"
          onPress={props.onOpenSettings}
          class="rounded-(--radius) border border-border px-2 py-1.5 active:bg-muted"
        >
          <Text class="text-sm text-foreground">设置</Text>
        </Button>
      </If>
    </View>
      <View class="flex-row flex-wrap items-center gap-2 border-t border-border px-3 py-1.5">
        <View class="w-44">
          <Select
            testID="account-select"
            items={accountItems()}
            value={props.activeAccountId() ?? ""}
            onChange={({ value }) => {
              if (value === "__add__") {
                props.onAddAccount();
                return;
              }
              if (typeof value === "string" && value) {
                props.onSwitchAccount(value);
              }
            }}
            accessibilityLabel="账号"
            popupClass="rounded-(--radius) border border-border bg-popover p-1 shadow-md"
            backdropClass="bg-black/30"
            itemClass="rounded-(--radius) px-2 py-1.5 text-sm text-popover-foreground focus:bg-accent selected:font-medium"
            trigger={
              <View
                testID="account-trigger"
                class="flex-row items-center justify-between gap-2 rounded-(--radius) border border-input bg-background px-2 py-1 active:bg-accent"
              >
                <Text class="text-xs text-foreground" style={{ numberOfLines: 1 }}>
                  账号：{activeAccountTitle()}
                </Text>
                <Text class="text-xs text-muted-foreground">▾</Text>
              </View>
            }
          />
        </View>
        <View class="w-44">
          <Select
            testID="agent-select"
            items={agentItems()}
            value={props.selectedAgent() ?? ""}
            onChange={({ value }) => {
              props.onSelectAgent(typeof value === "string" && value ? value : null);
            }}
            accessibilityLabel="助手"
            popupClass="rounded-(--radius) border border-border bg-popover p-1 shadow-md"
            backdropClass="bg-black/30"
            itemClass="rounded-(--radius) px-2 py-1.5 text-sm text-popover-foreground focus:bg-accent selected:font-medium"
            trigger={
              <View
                testID="agent-trigger"
                class="flex-row items-center justify-between gap-2 rounded-(--radius) border border-input bg-background px-2 py-1 active:bg-accent"
              >
                <Text class="text-xs text-foreground" style={{ numberOfLines: 1 }}>
                  助手：{selectedAgentTitle()}
                </Text>
                <Text class="text-xs text-muted-foreground">▾</Text>
              </View>
            }
          />
        </View>
        <If when={reasoningSupported()}>
          <View class="w-36">
            <Select
              testID="reasoning-select"
              items={reasoningItems()}
              value={props.reasoningEffort() ?? ""}
              onChange={({ value }) => {
                const effort =
                  value === "minimal" || value === "low" || value === "medium" || value === "high"
                    ? (value as ReasoningEffort)
                    : null;
                props.onSelectReasoning(effort);
              }}
              accessibilityLabel="推理强度"
              popupClass="rounded-(--radius) border border-border bg-popover p-1 shadow-md"
              backdropClass="bg-black/30"
              itemClass="rounded-(--radius) px-2 py-1.5 text-sm text-popover-foreground focus:bg-accent selected:font-medium"
              trigger={
                <View
                  testID="reasoning-trigger"
                  class="flex-row items-center justify-between gap-2 rounded-(--radius) border border-input bg-background px-2 py-1 active:bg-accent"
                >
                  <Text class="text-xs text-foreground" style={{ numberOfLines: 1 }}>
                    推理：{reasoningTitle()}
                  </Text>
                  <Text class="text-xs text-muted-foreground">▾</Text>
                </View>
              }
            />
          </View>
        </If>
        <Text class="text-[11px] text-muted-foreground" style={{ numberOfLines: 1 }}>
          {props.selectedAgent()
            ? "自定义助手会使用自己的指令、工具与预算"
            : "通用助手"}
        </Text>
      </View>
    </View>
  );
}
