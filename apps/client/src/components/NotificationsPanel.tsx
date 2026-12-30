import { Scroll, Text, View } from "nsh";
import type { Accessor } from "nsh";
import { Button, Dialog } from "nsh/base";

import type { NotificationItem } from "../api";

export interface NotificationsPanelProps {
  notifications: Accessor<NotificationItem[]>;
  systemPermission: Accessor<string>;
  onRefresh: () => void;
  onMarkRead: (id: string) => void;
  onMarkAllRead: () => void;
  onEnableSystem: () => void;
  onOpenLink: (link: string) => void;
  onClose: () => void;
}

export function NotificationsPanel(props: NotificationsPanelProps) {
  const unread = (): number =>
    props.notifications().filter((item) => !item.read_at).length;
  const systemLabel = (): string => {
    switch (props.systemPermission()) {
      case "granted":
        return "已开启";
      case "denied":
        return "被系统禁用";
      case "unavailable":
        return "当前平台不可用";
      default:
        return "未开启";
    }
  };

  return (
    <Dialog closeOnBackdropPress={true}
      testID="notifications-dialog"
      open={true}
      onOpenChange={({ open }) => {
        if (!open) props.onClose();
      }}
      animation="fade"
      backdropClass="bg-black/30"
      accessibilityLabel="通知"
      class="m-auto w-[520px] gap-3 rounded-(--radius) bg-background p-4"
      style={{ maxWidth: "95%" }}
    >
      <View class="flex-row items-center justify-between">
        <View class="gap-0.5">
          <Text class="text-base font-semibold text-foreground">通知</Text>
          <Text class="text-xs text-muted-foreground">{unread()} 条未读</Text>
        </View>
        <View class="flex-row items-center gap-2">
          <Button
            testID="notifications-refresh"
            onPress={props.onRefresh}
            class="rounded-(--radius) border border-border px-2 py-1 active:bg-muted"
          >
            <Text class="text-xs text-foreground">刷新</Text>
          </Button>
          <Button
            testID="notifications-read-all"
            disabled={unread() === 0}
            onPress={props.onMarkAllRead}
            class="rounded-(--radius) border border-border px-2 py-1 active:bg-muted disabled:opacity-50"
          >
            <Text class="text-xs text-foreground">全部已读</Text>
          </Button>
          <Button
            testID="notifications-close"
            onPress={props.onClose}
            class="rounded-(--radius) border border-border px-2 py-1 active:bg-muted"
          >
            <Text class="text-xs text-foreground">关闭</Text>
          </Button>
        </View>
      </View>

      <View class="flex-row items-center justify-between gap-2 rounded-(--radius) bg-muted/30 px-2 py-1.5">
        <Text testID="notifications-system-status" class="text-xs text-muted-foreground">
          系统通知：{systemLabel()}
        </Text>
        <If when={props.systemPermission() === "default"}>
          <Button
            testID="notifications-enable-system"
            onPress={props.onEnableSystem}
            class="rounded-(--radius) border border-border px-2 py-1 active:bg-muted"
          >
            <Text class="text-xs text-foreground">开启系统通知</Text>
          </Button>
        </If>
      </View>

      <Scroll style={{ maxHeight: 460 }} contentStyle={{ gap: 8 }}>
        <If when={props.notifications().length === 0}>
          <View class="rounded-(--radius) border border-dashed border-border p-4">
            <Text class="text-sm text-muted-foreground">暂无通知</Text>
          </View>
        </If>
        <Each of={props.notifications()} key={(item) => item.id}>
          {(item) => (
            <View
              testID={`notification-${item().id}`}
              class={
                item().read_at
                  ? "gap-1 rounded-(--radius) border border-border p-3"
                  : "gap-1 rounded-(--radius) border border-primary/30 bg-primary/5 p-3"
              }
            >
              <View class="flex-row items-center justify-between gap-2">
                <Text class="text-sm font-medium text-foreground">{item().title}</Text>
                <Text class="text-[11px] text-muted-foreground">
                  {item().created_at.slice(0, 16).replace("T", " ")}
                </Text>
              </View>
              <Text class="text-xs text-muted-foreground">{item().body}</Text>
              <View class="flex-row items-center gap-2">
                <If when={Boolean(item().link?.startsWith("session:"))}>
                  <Button
                    testID={`notification-open-${item().id}`}
                    onPress={() => {
                      if (item().link) props.onOpenLink(item().link ?? "");
                    }}
                    class="rounded-(--radius) bg-primary/10 px-2 py-1 active:bg-primary/20"
                  >
                    <Text class="text-xs text-primary">打开会话</Text>
                  </Button>
                </If>
                <If when={!item().read_at}>
                  <Button
                    testID={`notification-read-${item().id}`}
                    onPress={() => props.onMarkRead(item().id)}
                    class="rounded-(--radius) border border-border px-2 py-1 active:bg-muted"
                  >
                    <Text class="text-xs text-foreground">标为已读</Text>
                  </Button>
                </If>
              </View>
            </View>
          )}
        </Each>
      </Scroll>
    </Dialog>
  );
}
