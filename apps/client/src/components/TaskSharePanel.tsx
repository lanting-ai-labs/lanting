import { Clipboard, openUrl, Scroll, signal, Text, View } from "nsh";
import { Button, Dialog, TextView } from "nsh/base";

import {
  createTaskShare,
  listTaskShares,
  revokeTaskShare,
} from "../api";
import type { ScheduledTask, TaskShare } from "../api";
import { apiBaseUrl } from "../config";
import { describeError } from "../format";

export interface TaskSharePanelProps {
  task: ScheduledTask;
  onClose: () => void;
}

function publicUrl(path: string): string {
  return `${apiBaseUrl().replace(/\/+$/, "")}${path}`;
}

export function TaskSharePanel(props: TaskSharePanelProps) {
  const shares = signal<TaskShare[]>([]);
  const link = signal<string | null>(null);
  const linkShareId = signal<string | null>(null);
  const message = signal<string | null>(null);
  const busy = signal(false);

  const load = async (): Promise<void> => {
    try {
      shares.set(await listTaskShares(props.task.id));
    } catch (error) {
      message.set(describeError(error));
    }
  };

  const create = async (): Promise<void> => {
    message.set(null);
    busy.set(true);
    try {
      const created = await createTaskShare(props.task.id);
      link.set(publicUrl(created.path));
      linkShareId.set(created.share.id);
      shares.update((list) => [created.share, ...list]);
      message.set("分享链接已生成，仅显示一次");
    } catch (error) {
      message.set(describeError(error));
    } finally {
      busy.set(false);
    }
  };

  const copy = async (): Promise<void> => {
    const url = link();
    if (!url) return;
    try {
      const result = await Clipboard.writeText(url);
      message.set(result === "failed" ? "复制失败" : "分享链接已复制");
    } catch (error) {
      message.set(describeError(error));
    }
  };

  const revoke = async (share: TaskShare): Promise<void> => {
    try {
      const updated = await revokeTaskShare(share.id);
      shares.update((list) =>
        list.map((item) => (item.id === share.id ? updated : item)),
      );
      if (linkShareId() === share.id) {
        link.set(null);
        linkShareId.set(null);
      }
      message.set("分享链接已撤销");
    } catch (error) {
      message.set(describeError(error));
    }
  };

  void load();

  return (
    <Dialog closeOnBackdropPress={true}
      testID="task-share-dialog"
      open={true}
      onOpenChange={({ open }) => {
        if (!open) props.onClose();
      }}
      animation="fade"
      backdropClass="bg-black/30"
      accessibilityLabel="分享任务"
      class="m-auto w-[560px] gap-3 rounded-(--radius) bg-background p-4"
      style={{ maxWidth: "95%" }}
    >
      <View class="flex-row items-center justify-between">
        <View class="gap-0.5">
          <Text class="text-base font-semibold text-foreground">
            分享任务 · {props.task.name}
          </Text>
          <Text class="text-xs text-muted-foreground">
            公开页面包含任务名称、提示词、调度配置与模型，不包含账号、运行历史或 Webhook 密钥。
          </Text>
        </View>
        <Button
          testID="task-share-close"
          onPress={props.onClose}
          class="rounded-(--radius) border border-border px-2 py-1 active:bg-muted"
        >
          <Text class="text-xs text-foreground">关闭</Text>
        </Button>
      </View>

      <Button
        testID="task-share-create"
        disabled={busy()}
        onPress={() => {
          void create();
        }}
        class="items-center rounded-(--radius) bg-primary px-3 py-2 active:bg-primary/90 disabled:opacity-50"
      >
        <Text class="text-sm text-primary-foreground">
          {busy() ? "正在生成…" : "生成新链接"}
        </Text>
      </Button>

      <If when={link()}>
        {(url) => (
          <View class="gap-2 rounded-(--radius) border border-primary/30 bg-primary/5 p-2">
            <TextView
              testID="task-share-link"
              markdown={url() ?? ""}
              selectable
              class="text-xs text-foreground"
            />
            <View class="flex-row items-center gap-2">
              <Button
                testID="task-share-copy"
                onPress={() => {
                  void copy();
                }}
                class="rounded-(--radius) border border-border bg-background px-2 py-1 active:bg-muted"
              >
                <Text class="text-xs text-foreground">复制链接</Text>
              </Button>
              <Button
                testID="task-share-open"
                onPress={() => {
                  const value = link();
                  if (value) void openUrl(value);
                }}
                class="rounded-(--radius) border border-border bg-background px-2 py-1 active:bg-muted"
              >
                <Text class="text-xs text-foreground">打开</Text>
              </Button>
            </View>
          </View>
        )}
      </If>

      <If when={shares().length > 0}>
        <Scroll style={{ maxHeight: 180 }} contentStyle={{ gap: 6 }}>
          <Each of={shares()} key={(share) => share.id}>
            {(share) => (
              <View
                testID={`task-share-row-${share().id}`}
                class="flex-row items-center justify-between gap-2 rounded-(--radius) border border-border px-2 py-1.5"
              >
                <Text class="flex-1 text-xs text-foreground" style={{ numberOfLines: 1 }}>
                  {share().revoked_at
                    ? "已撤销"
                    : share().expires_at
                      ? `有效期至 ${share().expires_at}`
                      : "长期有效"}{" "}
                  · {share().id}
                </Text>
                <If when={!share().revoked_at}>
                  <Button
                    testID={`task-share-revoke-${share().id}`}
                    onPress={() => {
                      void revoke(share());
                    }}
                    class="rounded-(--radius) px-2 py-1 active:bg-destructive/10"
                  >
                    <Text class="text-xs text-destructive">撤销</Text>
                  </Button>
                </If>
              </View>
            )}
          </Each>
        </Scroll>
      </If>

      <If when={message()}>
        {(text) => (
          <Text testID="task-share-message" class="text-xs text-muted-foreground">
            {text()}
          </Text>
        )}
      </If>
    </Dialog>
  );
}
