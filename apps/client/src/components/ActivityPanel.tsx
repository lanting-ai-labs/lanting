import { Scroll, signal, Text, View } from "nsh";
import type { Accessor } from "nsh";
import { Button, Dialog } from "nsh/base";

import { getActivity } from "../api";
import type { Activity, ActivityItem } from "../api";
import { describeError } from "../format";

export interface ActivityPanelProps {
  onOpenLink: (link: string) => void;
  onClose: () => void;
}

type ActivitySectionKey = keyof Activity;

interface ActivitySectionConfig {
  key: ActivitySectionKey;
  title: string;
  empty: string;
}

const SECTIONS: ActivitySectionConfig[] = [
  { key: "working", title: "正在执行", empty: "当前没有正在执行的运行" },
  { key: "done", title: "已完成", empty: "还没有最近完成的运行" },
  { key: "watching", title: "持续关注", empty: "还没有持续关注的定时任务" },
  { key: "reminders", title: "最近提醒", empty: "暂无最近提醒" },
];

function emptyActivity(): Activity {
  return { working: [], done: [], watching: [], reminders: [] };
}

function statusLabel(status: string): string {
  switch (status) {
    case "queued":
      return "排队中";
    case "streaming":
      return "生成中";
    case "tool_call":
      return "调用工具";
    case "waiting_approval":
      return "等待审批";
    case "completed":
      return "已完成";
    case "failed":
      return "失败";
    case "cancelled":
      return "已取消";
    case "watching":
      return "持续关注";
    case "unread":
      return "未读";
    case "read":
      return "已读";
    default:
      return status;
  }
}

function formatTime(raw?: string | null): string {
  if (!raw) return "";
  const parsed = new Date(raw);
  return Number.isNaN(parsed.getTime()) ? raw : parsed.toLocaleString();
}

function ActivitySection(props: {
  section: string;
  title: string;
  empty: string;
  items: Accessor<ActivityItem[]>;
  onOpenLink: (link: string) => void;
}) {
  return (
    <View class="gap-2">
      <View class="flex-row items-center justify-between">
        <Text class="text-sm font-semibold text-foreground">{props.title}</Text>
        <Text testID={`activity-count-${props.section}`} class="text-[11px] text-muted-foreground">
          {props.items().length}
        </Text>
      </View>
      <If when={props.items().length === 0}>
        <View class="rounded-(--radius) border border-dashed border-border px-3 py-2">
          <Text class="text-xs text-muted-foreground">{props.empty}</Text>
        </View>
      </If>
      <Each of={props.items()} key={(item) => `${props.section}-${item.id}`}>
        {(item) => (
          <View
            testID={`activity-${props.section}-${item().id}`}
            class="gap-1 rounded-(--radius) border border-border p-3"
          >
            <View class="flex-row items-center justify-between gap-2">
              <Text class="flex-1 text-sm font-medium text-foreground" style={{ numberOfLines: 1 }}>
                {item().title}
              </Text>
              <View class="rounded-(--radius) bg-muted px-2 py-0.5">
                <Text
                  testID={`activity-${props.section}-${item().id}-status`}
                  class="text-[11px] text-muted-foreground"
                >
                  {statusLabel(item().status)}
                </Text>
              </View>
            </View>
            <Text class="text-xs text-muted-foreground">{item().detail}</Text>
            <View class="flex-row items-center justify-between gap-2">
              <Text class="text-[11px] text-muted-foreground">
                {item().due_at
                  ? `下次 ${formatTime(item().due_at)}`
                  : formatTime(item().occurred_at)}
              </Text>
              <If when={Boolean(item().link?.startsWith("session:"))}>
                <Button
                  testID={`activity-${props.section}-${item().id}-open`}
                  onPress={() => {
                    if (item().link) props.onOpenLink(item().link ?? "");
                  }}
                  class="rounded-(--radius) bg-primary/10 px-2 py-1 active:bg-primary/20"
                >
                  <Text class="text-xs text-primary">打开会话</Text>
                </Button>
              </If>
            </View>
          </View>
        )}
      </Each>
    </View>
  );
}

export function ActivityPanel(props: ActivityPanelProps) {
  const activity = signal<Activity>(emptyActivity());
  const loading = signal(false);
  const error = signal<string | null>(null);

  const load = async (): Promise<void> => {
    error.set(null);
    loading.set(true);
    try {
      activity.set(await getActivity(20));
    } catch (cause) {
      error.set(describeError(cause));
    } finally {
      loading.set(false);
    }
  };

  void load();

  return (
    <Dialog closeOnBackdropPress={true}
      testID="activity-dialog"
      open={true}
      onOpenChange={({ open }) => {
        if (!open) props.onClose();
      }}
      animation="fade"
      backdropClass="bg-black/30"
      accessibilityLabel="活动"
      class="m-auto w-[560px] gap-3 rounded-(--radius) bg-background p-4"
      style={{ maxWidth: "95%" }}
    >
      <View class="flex-row items-center justify-between">
        <View class="gap-0.5">
          <Text class="text-base font-semibold text-foreground">活动</Text>
          <Text class="text-xs text-muted-foreground">后台运行、持续关注与最近提醒</Text>
        </View>
        <View class="flex-row items-center gap-2">
          <Button
            testID="activity-refresh"
            disabled={loading()}
            onPress={() => {
              void load();
            }}
            class="rounded-(--radius) border border-border px-2 py-1 active:bg-muted disabled:opacity-50"
          >
            <Text class="text-xs text-foreground">{loading() ? "刷新中…" : "刷新"}</Text>
          </Button>
          <Button
            testID="activity-close"
            onPress={props.onClose}
            class="rounded-(--radius) border border-border px-2 py-1 active:bg-muted"
          >
            <Text class="text-xs text-foreground">关闭</Text>
          </Button>
        </View>
      </View>

      <If when={error()}>
        {(message) => (
          <Text testID="activity-error" class="text-xs text-destructive">
            {message()}
          </Text>
        )}
      </If>

      <Scroll style={{ maxHeight: 500 }} contentStyle={{ gap: 14 }}>
        <Each of={SECTIONS} key={(section) => section.key}>
          {(section) => (
            <ActivitySection
              section={section().key}
              title={section().title}
              empty={section().empty}
              items={() => activity()[section().key]}
              onOpenLink={props.onOpenLink}
            />
          )}
        </Each>
      </Scroll>
    </Dialog>
  );
}
