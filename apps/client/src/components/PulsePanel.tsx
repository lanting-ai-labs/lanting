import { Scroll, signal, Text, View } from "nsh";
import { Button, Dialog } from "nsh/base";

import { generatePulse, listPulse, markPulseRead } from "../api";
import type { PulseDigest } from "../api";
import { describeError } from "../format";

export interface PulsePanelProps {
  onClose: () => void;
}

function itemLabel(kind: string): string {
  switch (kind) {
    case "session":
      return "会话";
    case "memory":
      return "记忆";
    case "task":
      return "待办";
    default:
      return "提示";
  }
}

export function PulsePanel(props: PulsePanelProps) {
  const digests = signal<PulseDigest[]>([]);
  const message = signal<string | null>(null);
  const busy = signal(false);

  const load = async (): Promise<void> => {
    try {
      digests.set(await listPulse(10));
    } catch (error) {
      message.set(describeError(error));
    }
  };

  const generate = async (): Promise<void> => {
    message.set(null);
    busy.set(true);
    try {
      const digest = await generatePulse();
      digests.update((list) => [digest, ...list]);
    } catch (error) {
      message.set(describeError(error));
    } finally {
      busy.set(false);
    }
  };

  const markRead = async (digest: PulseDigest): Promise<void> => {
    try {
      const updated = await markPulseRead(digest.id);
      digests.update((list) =>
        list.map((item) => (item.id === digest.id ? updated : item)),
      );
    } catch (error) {
      message.set(describeError(error));
    }
  };

  void load();

  return (
    <Dialog closeOnBackdropPress={true}
      testID="pulse-dialog"
      open={true}
      onOpenChange={({ open }) => {
        if (!open) props.onClose();
      }}
      animation="fade"
      backdropClass="bg-black/30"
      accessibilityLabel="Pulse"
      class="m-auto w-[560px] gap-3 rounded-(--radius) bg-background p-4"
      style={{ maxWidth: "95%" }}
    >
      <View class="flex-row items-center justify-between">
        <View class="gap-0.5">
          <Text class="text-base font-semibold text-foreground">Pulse</Text>
          <Text class="text-xs text-muted-foreground">
            最近会话、长期记忆与待办的每日摘要
          </Text>
        </View>
        <View class="flex-row items-center gap-2">
          <Button
            testID="pulse-generate"
            disabled={busy()}
            onPress={() => {
              void generate();
            }}
            class="rounded-(--radius) bg-primary px-3 py-1.5 active:bg-primary/90 disabled:opacity-50"
          >
            <Text class="text-sm text-primary-foreground">
              {busy() ? "生成中…" : "生成今日 Pulse"}
            </Text>
          </Button>
          <Button
            testID="pulse-close"
            onPress={props.onClose}
            class="rounded-(--radius) border border-border px-2 py-1.5 active:bg-muted"
          >
            <Text class="text-sm text-foreground">关闭</Text>
          </Button>
        </View>
      </View>

      <If when={message()}>
        {(text) => (
          <Text testID="pulse-error" class="text-xs text-destructive">
            {text()}
          </Text>
        )}
      </If>

      <Scroll style={{ maxHeight: 480 }} contentStyle={{ gap: 12 }}>
        <If when={digests().length === 0}>
          <View class="rounded-(--radius) border border-dashed border-border p-4">
            <Text class="text-sm text-muted-foreground">
              还没有 Pulse，点击“生成今日 Pulse”创建第一份摘要。
            </Text>
          </View>
        </If>
        <Each of={digests()} key={(digest) => digest.id}>
          {(digest) => (
            <View
              testID={`pulse-digest-${digest().id}`}
              class="gap-2 rounded-(--radius) border border-border p-3"
            >
              <View class="flex-row items-center justify-between gap-2">
                <View class="flex-1 gap-0.5">
                  <Text class="text-sm font-semibold text-foreground">
                    {digest().title}
                  </Text>
                  <Text class="text-xs text-muted-foreground">
                    {digest().summary}
                  </Text>
                </View>
                <If when={!digest().read_at}>
                  <Button
                    testID={`pulse-mark-read-${digest().id}`}
                    onPress={() => {
                      void markRead(digest());
                    }}
                    class="rounded-(--radius) border border-border px-2 py-1 active:bg-muted"
                  >
                    <Text class="text-xs text-foreground">标记已读</Text>
                  </Button>
                </If>
              </View>
              <Each of={digest().items} key={(item, index) => `${digest().id}-${index}`}>
                {(item, index) => (
                  <View
                    testID={`pulse-item-${index()}`}
                    class="gap-0.5 rounded-(--radius) bg-muted/40 px-2 py-1.5"
                  >
                    <Text class="text-[11px] text-muted-foreground">
                      {itemLabel(item().kind)}
                    </Text>
                    <Text class="text-sm text-foreground">{item().title}</Text>
                    <Text class="text-xs text-muted-foreground">{item().detail}</Text>
                  </View>
                )}
              </Each>
            </View>
          )}
        </Each>
      </Scroll>
    </Dialog>
  );
}
