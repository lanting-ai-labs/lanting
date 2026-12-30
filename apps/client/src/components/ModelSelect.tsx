import { signal, Text, token, View } from "nsh";
import type { Accessor } from "nsh";
import { Select } from "nsh/base";
import type { SelectItem } from "nsh/base";

import { listModels } from "../api";
import type { ModelInfo } from "../api";
import { modelKey } from "../format";
import { UiIcon } from "./UiIcon";

export function modelSourceLabel(model: ModelInfo): string {
  if (model.source === "team") return "团队";
  if (model.source === "personal") return "个人";
  return "内置";
}

export function modelGroupLabel(model: ModelInfo): string {
  if (model.source === "team" || model.source === "personal") {
    return `${modelSourceLabel(model)} · ${model.config_name || model.provider}`;
  }
  return model.provider;
}

export function modelDisplayTitle(model: ModelInfo): string {
  const suffix =
    model.source === "team" || model.source === "personal"
      ? ` · ${modelSourceLabel(model)}`
      : "";
  return `${model.display_name}${suffix}`;
}

export function modelCapabilitySummary(model: ModelInfo): string {
  const parts: string[] = [];
  const context = model.capabilities.max_context_tokens;
  if (context > 0) {
    parts.push(
      context >= 1_000_000
        ? `${Math.round(context / 100_000) / 10}M`
        : context >= 1_000
          ? `${Math.round(context / 1_000)}K`
          : String(context),
    );
  }
  if (model.capabilities.vision) parts.push("多模态");
  if (model.capabilities.reasoning) parts.push("思考");
  if (model.capabilities.tools) parts.push("工具");
  return parts.join(" · ");
}

export interface ModelSelectProps {
  value: Accessor<string>;
  onChange: (value: string) => void;
  accessibilityLabel?: string;
  testID?: string;
  allowEmpty?: boolean;
  emptyLabel?: string;
  all?: boolean;
  onModels?: (models: ModelInfo[]) => void;
}

export function ModelSelect(props: ModelSelectProps) {
  const models = signal<ModelInfo[]>([]);

  const load = async (): Promise<void> => {
    try {
      const rows = await listModels({ all: props.all });
      models.set(rows);
      props.onModels?.(rows);
    } catch {
      // Keep the current value usable when the catalogue is unavailable.
    }
  };
  void load();

  const items = (): SelectItem[] => {
    const rows: SelectItem[] = props.allowEmpty
      ? [{ value: "", title: props.emptyLabel || "跟随默认" }]
      : [];
    const seen = new Set<string>();
    for (const model of models()) {
      const key = modelKey(model);
      if (seen.has(key)) continue;
      seen.add(key);
      rows.push({
        value: key,
        title: modelDisplayTitle(model),
        group: modelGroupLabel(model),
      });
    }
    const current = props.value().trim();
    if (current && !seen.has(current)) {
      rows.push({
        value: current,
        title: `${current} · 当前值`,
        group: "当前",
      });
    }
    return rows;
  };

  const currentTitle = (): string => {
    const current = props.value().trim();
    if (!current) return props.emptyLabel || "未选择模型";
    const found = models().find((model) => modelKey(model) === current);
    if (found) return found.display_name;
    return current;
  };

  return (
    <Select
      testID={props.testID}
      items={items()}
      value={props.value()}
      onChange={({ value }) => {
        if (typeof value === "string") props.onChange(value);
      }}
      accessibilityLabel={props.accessibilityLabel || "模型"}
      popupClass="rounded-xl border border-border bg-popover p-1.5 shadow-lg"
      backdropClass="bg-black/30"
      groupClass="px-2.5 pb-1 pt-2 text-[11px] font-medium text-muted-foreground"
      itemClass="rounded-lg px-2.5 py-2 text-sm text-popover-foreground focus:bg-accent selected:font-medium"
      trigger={
        <View
          class="h-10 flex-row items-center justify-between gap-2 rounded-[10px] border border-input bg-background px-2.5 active:bg-accent"
        >
          <Text
            class="min-w-0 flex-1 text-sm text-foreground"
            style={{ numberOfLines: 1 }}
          >
            {currentTitle()}
          </Text>
          <UiIcon
            name="chevron-down"
            size={13}
            color={token("muted-foreground")}
          />
        </View>
      }
    />
  );
}
