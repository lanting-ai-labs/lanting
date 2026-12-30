import { Scroll, signal, Text, token, View } from "nsh";
import { Button, Dialog, Input } from "nsh/base";

import {
  getLockedChatPin,
  getLockedChatUnlockToken,
  listLockedSessions,
  setLockedChatUnlockToken,
  unlockLockedChat,
  unlockSession,
} from "../api";
import type { Session } from "../api";
import { describeError } from "../format";

const fieldStyle = {
  paddingHorizontal: 10,
  paddingVertical: 8,
  borderWidth: 1,
  borderColor: token("input"),
  borderRadius: 8,
};

export interface LockedChatsPanelProps {
  onClose: () => void;
  onOpenSession: (session: Session) => void;
  onSessionsChanged: (sessions: Session[]) => void;
  onSessionUnlocked?: () => void;
}

export function LockedChatsPanel(props: LockedChatsPanelProps) {
  const pin = signal("");
  const configured = signal(true);
  const unlocked = signal(false);
  const sessions = signal<Session[]>([]);
  const message = signal<string | null>(null);
  const busy = signal(false);
  const unlockingId = signal<string | null>(null);

  const load = async (): Promise<void> => {
    try {
      const status = await getLockedChatPin();
      configured.set(status.configured);
      if (!status.configured) {
        message.set("请先在设置 → 个人中设置锁定会话 PIN");
        return;
      }
      if (getLockedChatUnlockToken()) {
        const rows = await listLockedSessions();
        sessions.set(rows);
        unlocked.set(true);
        props.onSessionsChanged(rows);
      }
    } catch (error) {
      message.set(describeError(error));
    }
  };

  const unlock = async (): Promise<void> => {
    if (!/^\d{4}$/.test(pin().trim())) {
      message.set("请输入 4 位数字 PIN");
      return;
    }
    message.set(null);
    busy.set(true);
    try {
      await unlockLockedChat(pin().trim());
      const rows = await listLockedSessions();
      sessions.set(rows);
      unlocked.set(true);
      pin.set("");
      props.onSessionsChanged(rows);
      if (rows.length === 0) message.set("没有锁定的会话");
    } catch (error) {
      message.set(describeError(error));
    } finally {
      busy.set(false);
    }
  };

  const unlockOne = async (session: Session): Promise<void> => {
    unlockingId.set(session.id);
    message.set(null);
    try {
      await unlockSession(session.id);
      const remaining = sessions().filter((item) => item.id !== session.id);
      sessions.set(remaining);
      props.onSessionsChanged(remaining);
      props.onSessionUnlocked?.();
      message.set(`已解锁“${session.title || session.id}”`);
    } catch (error) {
      message.set(describeError(error));
    } finally {
      unlockingId.set(null);
    }
  };

  void load();

  return (
    <Dialog closeOnBackdropPress={true}
      testID="locked-chats-dialog"
      open={true}
      onOpenChange={({ open }) => {
        if (!open) props.onClose();
      }}
      animation="fade"
      backdropClass="bg-black/30"
      accessibilityLabel="锁定会话"
      class="m-auto w-[520px] gap-3 rounded-(--radius) bg-background p-4"
      style={{ maxWidth: "95%" }}
    >
      <View class="flex-row items-center justify-between gap-3">
        <Text class="text-base font-semibold text-foreground">锁定会话</Text>
        <Button
          testID="locked-chats-close"
          onPress={props.onClose}
          class="rounded-(--radius) border border-border px-2 py-1 active:bg-muted"
        >
          <Text class="text-xs text-foreground">关闭</Text>
        </Button>
      </View>

      <If when={configured() && !unlocked()}>
        <View class="flex-row items-center gap-2">
          <Input
            testID="locked-chats-pin"
            value={pin()}
            onChange={({ value }) => pin.set(value)}
            onSubmit={() => {
              void unlock();
            }}
            placeholder="输入 4 位 PIN"
            masked
            maxLength={4}
            keyboardType="numeric"
            autoComplete="off"
            returnKeyType="done"
            submitBehavior="submit"
            style={{ ...fieldStyle, flex: 1 }}
          />
          <Button
            testID="locked-chats-unlock"
            disabled={busy()}
            onPress={() => {
              void unlock();
            }}
            class="rounded-(--radius) bg-primary px-3 py-2 active:bg-primary/90 disabled:opacity-50"
          >
            <Text class="text-sm text-primary-foreground">
              {busy() ? "验证中…" : "解锁"}
            </Text>
          </Button>
        </View>
      </If>

      <If when={unlocked()}>
        <View class="gap-2">
          <View class="flex-row items-center justify-between gap-2">
            <Text class="text-xs text-muted-foreground">
              解锁有效期 15 分钟 · {sessions().length} 个会话
            </Text>
            <Button
              testID="locked-chats-reverify"
              onPress={() => {
                setLockedChatUnlockToken(null);
                unlocked.set(false);
                sessions.set([]);
                props.onSessionsChanged([]);
              }}
              class="rounded-(--radius) border border-border px-2 py-1 active:bg-muted"
            >
              <Text class="text-xs text-foreground">重新验证</Text>
            </Button>
          </View>
          <If when={sessions().length === 0}>
            <Text testID="locked-chats-empty" class="text-sm text-muted-foreground">
              没有锁定的会话
            </Text>
          </If>
          <Scroll style={{ maxHeight: 360 }} contentStyle={{ gap: 8 }}>
            <Each of={sessions()} key={(session) => session.id}>
              {(session) => (
                <View
                  testID={`locked-session-${session().id}`}
                  class="flex-row items-center gap-2 rounded-(--radius) border border-border p-2"
                >
                  <Button
                    testID={`locked-session-open-${session().id}`}
                    onPress={() => {
                      props.onOpenSession(session());
                      props.onClose();
                    }}
                    class="flex-1 rounded-(--radius) px-2 py-1.5 text-left active:bg-muted"
                  >
                    <Text
                      class="text-sm text-foreground"
                      style={{ numberOfLines: 1 }}
                    >
                      {session().title || session().id}
                    </Text>
                  </Button>
                  <Button
                    testID={`locked-session-unlock-${session().id}`}
                    disabled={unlockingId() === session().id}
                    onPress={() => {
                      void unlockOne(session());
                    }}
                    class="rounded-(--radius) border border-border px-2 py-1 active:bg-muted disabled:opacity-50"
                  >
                    <Text class="text-xs text-foreground">
                      {unlockingId() === session().id ? "解锁中…" : "解除锁定"}
                    </Text>
                  </Button>
                </View>
              )}
            </Each>
          </Scroll>
        </View>
      </If>

      <If when={message()}>
        {(text) => (
          <Text testID="locked-chats-message" class="text-xs text-muted-foreground">
            {text()}
          </Text>
        )}
      </If>
    </Dialog>
  );
}
