import { Text, View } from "nsh";
import type { Accessor } from "nsh";
import { Button, Select } from "nsh/base";
import type { SelectItem } from "nsh/base";

import type { Membership, ModelInfo, UsageSummary } from "../api";
import { modelKey } from "../format";

export interface TopBarProps {
  models: Accessor<ModelInfo[]>;
  spaces: Accessor<Membership[]>;
  activeSpace: Accessor<string | null>;
  selectedModel: Accessor<string | null>;
  usage: Accessor<UsageSummary | null>;
  narrow: Accessor<boolean>;
  onSelectModel: (value: string | null) => void;
  onSelectSpace: (value: string) => void;
  onOpenSettings: () => void;
}

function usageText(usage: UsageSummary | null): string {
  if (!usage) return "用量：—";
  return `用量：${usage.input_tokens} in / ${usage.output_tokens} out · ${usage.runs} runs`;
}

export function TopBar(props: TopBarProps) {
  const modelItems = (): SelectItem[] =>
    props.models().map((model) => ({
      value: modelKey(model),
      title: model.display_name,
      group: model.provider,
    }));

  const selectedTitle = (): string => {
    const key = props.selectedModel();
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

  return (
    <View class="flex-row items-center gap-2 border-b border-border bg-background px-3 py-2">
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
          testID="settings-button"
          onPress={props.onOpenSettings}
          class="rounded-(--radius) border border-border px-2 py-1.5 active:bg-muted"
        >
          <Text class="text-sm text-foreground">设置</Text>
        </Button>
      </If>
    </View>
  );
}
