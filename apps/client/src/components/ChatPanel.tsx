import { List, platform, Text, View } from "nsh";
import type { Accessor } from "nsh";
import { Button, Input, TextView } from "nsh/base";

import type { ChatMessage } from "../format";

export interface ChatPanelProps {
  title: Accessor<string | null>;
  messages: Accessor<ChatMessage[]>;
  draft: Accessor<string>;
  running: Accessor<boolean>;
  narrow: Accessor<boolean>;
  onDraftChange: (value: string) => void;
  onSend: () => void;
  onStop: () => void;
  onToggleTool: (id: string) => void;
}

const keyboardDismissMode =
  platform.select<"none" | "on-drag" | "interactive">({
    ios: "interactive",
    android: "on-drag",
    default: "on-drag",
  }) ?? "on-drag";

const returnKeyType =
  platform.select<"send" | "done">({ ios: "send", android: "done", default: "send" }) ?? "send";

export function ChatPanel(props: ChatPanelProps) {
  return (
    <View class="flex-1" style={{ paddingBottom: "env(keyboard-inset-height)" }}>
      <If when={props.narrow()}>
        <View class="flex-row items-center justify-between border-b border-border px-3 py-2">
          <Text
            testID="chat-title"
            class="flex-1 text-sm font-semibold text-foreground"
            style={{ numberOfLines: 1 }}
          >
            {props.title() ?? "新会话"}
          </Text>
        </View>
      </If>

      <List
        testID="messages"
        each={props.messages()}
        keyExtractor={(message) => message.id}
        estimatedItemSize={72}
        style={{ flex: 1 }}
        contentStyle={{ padding: 12, gap: 8 }}
        maintainVisibleContentPosition={{ autoscrollToBottomThreshold: 80 }}
        keyboardDismissMode={keyboardDismissMode}
        empty={
          <View class="items-center justify-center p-6">
            <Text class="text-sm text-muted-foreground">发送一条消息开始对话</Text>
          </View>
        }
      >
        {(message) => <MessageRow message={message} onToggleTool={props.onToggleTool} />}
      </List>

      <View class="flex-row items-end gap-2 border-t border-border p-3">
        <Input
          testID="message-input"
          value={props.draft()}
          onChange={({ value }) => props.onDraftChange(value)}
          onSubmit={() => props.onSend()}
          placeholder="输入消息，回车发送"
          returnKeyType={returnKeyType}
          submitBehavior="submit"
          style={{
            flex: 1,
            paddingHorizontal: 12,
            paddingVertical: 8,
            borderWidth: 1,
            borderColor: "#d0d7de",
            borderRadius: 8,
          }}
        />
        <If
          when={props.running()}
          else={
            <Button
              testID="send-message"
              onPress={() => props.onSend()}
              disabled={props.draft().trim().length === 0}
              class="rounded-(--radius) bg-primary px-4 py-2.5 active:bg-primary/90 disabled:opacity-50"
            >
              <Text class="text-sm text-primary-foreground">发送</Text>
            </Button>
          }
        >
          <Button
            testID="stop-run"
            onPress={props.onStop}
            class="rounded-(--radius) bg-destructive px-4 py-2.5"
          >
            <Text class="text-sm text-primary-foreground">停止</Text>
          </Button>
        </If>
      </View>
    </View>
  );
}

function MessageRow(props: { message: () => ChatMessage; onToggleTool: (id: string) => void }) {
  return (
    <If
      when={props.message().role === "tool"}
      else={
        <View class={props.message().role === "user" ? "items-end" : "items-start"}>
          <View
            class={
              props.message().role === "user"
                ? "max-w-[80%] rounded-(--radius) bg-muted px-3 py-2"
                : "w-full"
            }
          >
            <TextView
              markdown={props.message().text}
              options={{ streaming: props.message().streaming }}
              selectable
              class={props.message().role === "user" ? "text-sm text-foreground" : "text-foreground"}
            />
          </View>
        </View>
      }
    >
      <ToolRow message={props.message} onToggle={props.onToggleTool} />
    </If>
  );
}

function ToolRow(props: { message: () => ChatMessage; onToggle: (id: string) => void }) {
  return (
    <View class="rounded-(--radius) border border-border bg-muted/40">
      <View
        onPress={() => props.onToggle(props.message().id)}
        class="flex-row items-center gap-2 px-3 py-2 active:bg-muted"
      >
        <Text class="text-xs text-muted-foreground">{props.message().collapsed ? "▸" : "▾"}</Text>
        <Text class="flex-1 text-xs text-muted-foreground" style={{ numberOfLines: 1 }}>
          {props.message().title ?? ""}
        </Text>
      </View>
      <If when={!props.message().collapsed}>
        <View class="border-t border-border px-3 py-2">
          <Text class="text-xs text-foreground">{props.message().detail ?? ""}</Text>
        </View>
      </If>
    </View>
  );
}
