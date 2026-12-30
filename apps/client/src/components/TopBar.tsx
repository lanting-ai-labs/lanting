import { Text, token, View, windowSize } from "nsh";
import type { Accessor } from "nsh";
import { Button, Select } from "nsh/base";
import type { SelectItem } from "nsh/base";

import type { Agent, Membership, ModelInfo, ReasoningEffort, UsageSummary } from "../api";
import { modelKey } from "../format";
import type { StoredAccount } from "../vault";
import { UiIcon } from "./UiIcon";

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
  sidebarVisible: Accessor<boolean>;
  onToggleSidebar: () => void;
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
      title: `${space.parent_space_id ? "↳ " : ""}${space.space_name} · ${space.role}`,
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
  const accountInitial = (): string => {
    const title = activeAccountTitle().trim();
    return title ? title.charAt(0).toUpperCase() : "L";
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

  const popupClass =
    "rounded-xl border border-border bg-popover p-1.5 shadow-lg";
  const itemClass =
    "rounded-lg px-2.5 py-2 text-sm text-popover-foreground focus:bg-accent selected:font-medium";

  return (
    <View class="border-b border-border/60 bg-background">
      <View class="h-14 flex-row items-center gap-1 px-2.5">
        <Button
          testID="sidebar-toggle"
          accessibilityLabel={props.sidebarVisible() ? "收起边栏" : "展开边栏"}
          onPress={props.onToggleSidebar}
          class="h-9 w-9 items-center justify-center rounded-[10px] active:bg-accent"
        >
          <UiIcon name="panel-left" size={20} color={token("foreground")} />
        </Button>

        <If when={!props.narrow()}>
          <View class="max-w-32">
            <Select
              testID="space-select"
              items={spaceItems()}
              value={props.activeSpace()}
              onChange={({ value }) => {
                if (typeof value === "string" && value) props.onSelectSpace(value);
              }}
              accessibilityLabel="空间"
              popupClass={popupClass}
              backdropClass="bg-black/30"
              itemClass={itemClass}
              trigger={
                <View class="h-9 flex-row items-center gap-1 rounded-[10px] px-2.5 active:bg-accent">
                  <Text
                    class="text-[13px] text-muted-foreground"
                    style={{ numberOfLines: 1 }}
                  >
                    {activeSpaceTitle()}
                  </Text>
                  <UiIcon name="chevron-down" size={13} color={token("muted-foreground")} />
                </View>
              }
            />
          </View>
        </If>

        <View class="min-w-0 flex-1">
          <Select
            testID="model-select"
            items={modelItems()}
            value={props.selectedModel()}
            onChange={({ value }) => props.onSelectModel(value)}
            accessibilityLabel="模型"
            popupClass={popupClass}
            backdropClass="bg-black/30"
            groupClass="px-2.5 pb-1 pt-2 text-[11px] font-medium text-muted-foreground"
            itemClass={itemClass}
            trigger={
              <View
                testID="model-trigger"
                class="h-9 max-w-44 flex-row items-center gap-1.5 rounded-[10px] px-2 active:bg-accent"
              >
                <Text
                  class="text-[15px] font-semibold text-foreground"
                  style={{ numberOfLines: 1 }}
                >
                  {selectedTitle()}
                </Text>
                <UiIcon name="chevron-down" size={13} color={token("muted-foreground")} />
              </View>
            }
          />
        </View>

        <If when={!props.narrow()}>
          <View class="max-w-28">
            <Select
              testID="agent-select"
              items={agentItems()}
              value={props.selectedAgent() ?? ""}
              onChange={({ value }) => {
                props.onSelectAgent(typeof value === "string" && value ? value : null);
              }}
              accessibilityLabel="助手"
              popupClass={popupClass}
              backdropClass="bg-black/30"
              itemClass={itemClass}
              trigger={
                <View
                  testID="agent-trigger"
                  class="h-9 flex-row items-center gap-1.5 rounded-[10px] px-2.5 active:bg-accent"
                >
                  <Text
                    class="text-[13px] text-muted-foreground"
                    style={{ numberOfLines: 1 }}
                  >
                    {selectedAgentTitle()}
                  </Text>
                  <UiIcon name="chevron-down" size={13} color={token("muted-foreground")} />
                </View>
              }
            />
          </View>
          <If when={reasoningSupported()}>
            <View class="max-w-24">
              <Select
                testID="reasoning-select"
                items={reasoningItems()}
                value={props.reasoningEffort() ?? ""}
                onChange={({ value }) => {
                  const effort =
                    value === "minimal" ||
                    value === "low" ||
                    value === "medium" ||
                    value === "high"
                      ? (value as ReasoningEffort)
                      : null;
                  props.onSelectReasoning(effort);
                }}
                accessibilityLabel="推理强度"
                popupClass={popupClass}
                backdropClass="bg-black/30"
                itemClass={itemClass}
                trigger={
                  <View
                    testID="reasoning-trigger"
                    class="h-9 flex-row items-center gap-1.5 rounded-[10px] px-2.5 active:bg-accent"
                  >
                    <Text
                      class="text-[13px] text-muted-foreground"
                      style={{ numberOfLines: 1 }}
                    >
                      {reasoningTitle()}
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
          </If>
        </If>

        <If when={!props.narrow()}>
          <Button
            testID="activity-button"
            accessibilityLabel="活动"
            onPress={props.onOpenActivity}
            class="h-8 w-8 items-center justify-center rounded-[10px] active:bg-accent"
          >
            <UiIcon name="activity" size={18} color={token("foreground")} />
          </Button>
          <Button
            testID="notifications-button"
            accessibilityLabel="通知"
            onPress={props.onOpenNotifications}
            class="relative h-8 w-8 items-center justify-center rounded-[10px] active:bg-accent"
          >
            <UiIcon name="bell" size={18} color={token("foreground")} />
            <If when={props.unreadNotifications() > 0}>
              <View class="absolute right-1.5 top-1.5 h-2 w-2 rounded-full bg-destructive" />
            </If>
          </Button>
          <Button
            testID="pulse-button"
            accessibilityLabel="Pulse"
            onPress={props.onOpenPulse}
            class="h-8 w-8 items-center justify-center rounded-[10px] active:bg-accent"
          >
            <UiIcon name="sparkles" size={18} color={token("foreground")} />
          </Button>
        </If>
        <Button
          testID="settings-button"
          accessibilityLabel="设置"
          onPress={props.onOpenSettings}
          class="h-8 w-8 items-center justify-center rounded-[10px] active:bg-accent"
        >
          <UiIcon name="settings" size={18} color={token("foreground")} />
        </Button>

        <If when={!props.narrow()}>
          <View class="max-w-32">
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
              popupClass={popupClass}
              backdropClass="bg-black/30"
              itemClass={itemClass}
              trigger={
                <View
                  testID="account-trigger"
                  class="h-8 flex-row items-center gap-1.5 rounded-full active:opacity-80"
                >
                  <View class="h-8 w-8 items-center justify-center rounded-full bg-primary">
                    <Text class="text-xs font-semibold text-primary-foreground">
                      {accountInitial()}
                    </Text>
                  </View>
                  <If when={windowSize().width >= 1200}>
                    <Text
                      class="text-xs text-muted-foreground"
                      style={{ numberOfLines: 1 }}
                    >
                      账号：{activeAccountTitle()}
                    </Text>
                  </If>
                </View>
              }
            />
          </View>
        </If>
      </View>
    </View>
  );
}
