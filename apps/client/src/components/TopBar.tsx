import { Text, token, View } from "nsh";
import type { Accessor } from "nsh";
import { Button, Select } from "nsh/base";
import type { SelectItem } from "nsh/base";

import type { Membership } from "../api";
import { UiIcon } from "./UiIcon";

export interface TopBarProps {
  spaces: Accessor<Membership[]>;
  activeSpace: Accessor<string | null>;
  unreadNotifications: Accessor<number>;
  narrow: Accessor<boolean>;
  sidebarVisible: Accessor<boolean>;
  summaryVisible: Accessor<boolean>;
  onToggleSidebar: () => void;
  onToggleSummary: () => void;
  onSelectSpace: (value: string) => void;
  onOpenPulse: () => void;
  onOpenActivity: () => void;
  onOpenNotifications: () => void;
}

export function TopBar(props: TopBarProps) {
  const spaceItems = (): SelectItem[] =>
    props.spaces().map((space) => ({
      value: space.space_id,
      title: `${space.parent_space_id ? "↳ " : ""}${space.space_name} · ${space.role}`,
    }));
  const activeSpaceTitle = (): string =>
    props.spaces().find((space) => space.space_id === props.activeSpace())
      ?.space_name ?? "选择空间";

  return (
    <View class="border-b border-border/60 bg-background">
      <View class="h-14 flex-row items-center gap-1 px-2.5">
        <Button
          testID="sidebar-toggle"
          accessibilityLabel={props.sidebarVisible() ? "收起边栏" : "展开边栏"}
          onPress={props.onToggleSidebar}
          class="h-9 w-9 items-center justify-center rounded-[8px] active:bg-accent"
        >
          <UiIcon name="panel-left" size={20} color={token("foreground")} />
        </Button>

        <If when={!props.narrow()}>
          <View class="max-w-56">
            <Select
              testID="space-select"
              items={spaceItems()}
              value={props.activeSpace()}
              onChange={({ value }) => {
                if (typeof value === "string" && value) props.onSelectSpace(value);
              }}
              accessibilityLabel="空间"
              popupClass="rounded-xl border border-border bg-popover p-1.5 shadow-lg"
              backdropClass="bg-black/30"
              itemClass="rounded-lg px-2.5 py-2 text-sm text-popover-foreground focus:bg-accent selected:font-medium"
              trigger={
                <View class="h-9 flex-row items-center gap-1 rounded-[8px] px-2.5 active:bg-accent">
                  <Text
                    class="text-[13px] text-muted-foreground"
                    style={{ numberOfLines: 1 }}
                  >
                    {activeSpaceTitle()}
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

        <View class="flex-1" />

        <Button
          testID="session-info-toggle"
          accessibilityLabel={props.summaryVisible() ? "收起会话信息" : "展开会话信息"}
          accessibilityState={{ expanded: props.summaryVisible() }}
          onPress={props.onToggleSummary}
          class={
            props.summaryVisible()
              ? "h-8 w-8 items-center justify-center rounded-[8px] bg-primary/10 active:bg-primary/15"
              : "h-8 w-8 items-center justify-center rounded-[8px] active:bg-accent"
          }
        >
          <UiIcon
            name="panel-right"
            size={18}
            color={token(props.summaryVisible() ? "primary" : "foreground")}
          />
        </Button>

        <If when={!props.narrow()}>
          <Button
            testID="activity-button"
            accessibilityLabel="活动"
            onPress={props.onOpenActivity}
            class="h-8 w-8 items-center justify-center rounded-[8px] active:bg-accent"
          >
            <UiIcon name="activity" size={18} color={token("foreground")} />
          </Button>
          <Button
            testID="notifications-button"
            accessibilityLabel="通知"
            onPress={props.onOpenNotifications}
            class="relative h-8 w-8 items-center justify-center rounded-[8px] active:bg-accent"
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
            class="h-8 w-8 items-center justify-center rounded-[8px] active:bg-accent"
          >
            <UiIcon name="sparkles" size={18} color={token("foreground")} />
          </Button>
        </If>
      </View>
    </View>
  );
}
