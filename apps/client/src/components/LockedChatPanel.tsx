import { signal, Text, token, View } from "nsh";
import type { Accessor } from "nsh";
import { AlertDialog, Button, Input } from "nsh/base";

import {
  removeLockedChatPin,
  setLockedChatPin,
} from "../api";
import type { LockedChatPinStatus } from "../api";
import { describeError } from "../format";

const fieldStyle = {
  paddingHorizontal: 10,
  paddingVertical: 8,
  borderWidth: 1,
  borderColor: token("input"),
  borderRadius: 8,
};

export interface LockedChatPanelProps {
  status: Accessor<LockedChatPinStatus | null>;
  onStatusChange: (status: LockedChatPinStatus) => void;
  onUpdated?: () => void;
  onChanged?: () => void;
}

export function LockedChatPanel(props: LockedChatPanelProps) {
  const currentPin = signal("");
  const newPin = signal("");
  const confirmPin = signal("");
  const message = signal<string | null>(null);
  const saved = signal(false);
  const busy = signal(false);

  const pinValid = (value: string): boolean => /^\d{4}$/.test(value);

  const save = async (): Promise<void> => {
    const next = newPin().trim();
    const existing = props.status()?.configured ?? false;
    if (!pinValid(next)) {
      message.set("请输入 4 位数字 PIN");
      return;
    }
    if (existing && !pinValid(currentPin().trim())) {
      message.set("请输入当前 PIN");
      return;
    }
    if (!existing && next !== confirmPin().trim()) {
      message.set("两次输入的 PIN 不一致");
      return;
    }
    message.set(null);
    saved.set(false);
    busy.set(true);
    try {
      const updated = await setLockedChatPin({
        pin: next,
        current_pin: existing ? currentPin().trim() : undefined,
      });
      props.onStatusChange(updated);
      currentPin.set("");
      newPin.set("");
      confirmPin.set("");
      saved.set(true);
      props.onUpdated?.();
      props.onChanged?.();
    } catch (error) {
      message.set(describeError(error));
    } finally {
      busy.set(false);
    }
  };

  const remove = async (): Promise<void> => {
    const pin = currentPin().trim();
    if (!pinValid(pin)) {
      message.set("请输入当前 PIN");
      return;
    }
    const confirmed = await AlertDialog.show({
      closeOnBackdropPress: true,
      title: "关闭锁定会话？",
      description: "所有锁定会话将恢复显示在历史中，公开链接不会自动恢复。",
      actions: [
        { id: "cancel", label: "取消", role: "cancel" },
        { id: "remove", label: "关闭锁定", role: "destructive" },
      ],
    });
    if (confirmed.action !== "remove") return;
    message.set(null);
    busy.set(true);
    try {
      const updated = await removeLockedChatPin(pin);
      props.onStatusChange(updated);
      currentPin.set("");
      newPin.set("");
      confirmPin.set("");
      saved.set(false);
      message.set("已关闭锁定并解锁全部会话");
      props.onUpdated?.();
      props.onChanged?.();
    } catch (error) {
      message.set(describeError(error));
    } finally {
      busy.set(false);
    }
  };

  return (
    <View
      testID="locked-chat-panel"
      class="gap-2 rounded-(--radius) border border-border p-3"
    >
      <Text class="text-sm font-medium text-foreground">锁定会话 PIN</Text>
      <Text testID="locked-chat-pin-status" class="text-xs text-muted-foreground">
        {props.status()?.configured ? "已设置 4 位 PIN" : "尚未设置 PIN"}
      </Text>
      <If when={props.status()?.configured}>
        <Input
          testID="locked-chat-current-pin"
          value={currentPin()}
          onChange={({ value }) => {
            saved.set(false);
            currentPin.set(value);
          }}
          placeholder="当前 PIN"
          masked
          maxLength={4}
          keyboardType="numeric"
          autoComplete="off"
          style={fieldStyle}
        />
      </If>
      <Input
        testID="locked-chat-new-pin"
        value={newPin()}
        onChange={({ value }) => {
          saved.set(false);
          newPin.set(value);
        }}
        placeholder={props.status()?.configured ? "新 PIN（4 位）" : "设置 PIN（4 位）"}
        masked
        maxLength={4}
        keyboardType="numeric"
        autoComplete="off"
        style={fieldStyle}
      />
      <If when={!(props.status()?.configured ?? false)}>
        <Input
          testID="locked-chat-confirm-pin"
          value={confirmPin()}
          onChange={({ value }) => {
            saved.set(false);
            confirmPin.set(value);
          }}
          placeholder="确认 PIN"
          masked
          maxLength={4}
          keyboardType="numeric"
          autoComplete="off"
          style={fieldStyle}
        />
      </If>
      <View class="flex-row flex-wrap items-center gap-2">
        <Button
          testID="locked-chat-pin-save"
          disabled={busy()}
          onPress={() => {
            void save();
          }}
          class="rounded-(--radius) bg-primary px-3 py-2 active:bg-primary/90 disabled:opacity-50"
        >
          <Text class="text-sm text-primary-foreground">
            {busy()
              ? "处理中…"
              : props.status()?.configured
                ? "更换 PIN"
                : "设置 PIN"}
          </Text>
        </Button>
        <If when={props.status()?.configured ?? false}>
          <Button
            testID="locked-chat-pin-remove"
            disabled={busy()}
            onPress={() => {
              void remove();
            }}
            class="rounded-(--radius) border border-destructive/40 px-3 py-2 active:bg-destructive/10 disabled:opacity-50"
          >
            <Text class="text-sm text-destructive">关闭锁定</Text>
          </Button>
        </If>
      </View>
      <If when={Boolean(props.status()?.locked_until)}>
        <Text testID="locked-chat-pin-throttled" class="text-xs text-destructive">
          PIN 尝试过多，暂时锁定：{props.status()?.locked_until}
        </Text>
      </If>
      <If when={saved()}>
        <Text testID="locked-chat-pin-saved" class="text-xs text-primary">
          PIN 已保存
        </Text>
      </If>
      <If when={message()}>
        {(text) => (
          <Text testID="locked-chat-pin-message" class="text-xs text-muted-foreground">
            {text()}
          </Text>
        )}
      </If>
    </View>
  );
}
