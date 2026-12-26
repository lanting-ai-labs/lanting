import { cleanup, List, signal, Text, View } from "nsh";
import { Button, Input, TextView } from "nsh/base";

import { cancelRun, createRun, createSession, listSessions, readToken } from "./api";
import type { Session } from "./api";
import { DeltaBuffer, subscribeRun } from "./sse";
import type { RunEvent, RunSubscription } from "./sse";

interface ChatMessage {
  id: string;
  role: "user" | "assistant" | "tool";
  text: string;
  streaming: boolean;
  title?: string;
  detail?: string;
  collapsed?: boolean;
}

function describeError(error: unknown): string {
  if (error !== null && typeof error === "object") {
    const e = error as { code?: string; message?: string };
    if (e.code === "ERR_ACCESS_DENIED") {
      return `网络请求被 capabilities 白名单拒绝（ERR_ACCESS_DENIED）：${e.message ?? ""}`;
    }
    if (e.message) return e.message;
    if (e.code) return e.code;
  }
  return String(error);
}

function formatDetail(value: unknown): string {
  if (typeof value === "string") return value;
  try {
    return JSON.stringify(value, null, 2) ?? String(value);
  } catch {
    return String(value);
  }
}

export function App() {
  const sessions = signal<Session[]>([]);
  const activeSessionId = signal<string | null>(null);
  const messages = signal<ChatMessage[]>([]);
  const draft = signal("");
  const errorText = signal<string | null>(null);
  const statusText = signal<string | null>(null);
  const running = signal(false);
  const currentRunId = signal<string | null>(null);

  let subscription: RunSubscription | null = null;
  let deltaBuffer: DeltaBuffer | null = null;
  let activeAssistantId: string | null = null;
  let nextLocalId = 0;

  const localId = (prefix: string): string => {
    nextLocalId += 1;
    return `${prefix}-${Date.now()}-${nextLocalId}`;
  };

  const appendMessage = (message: ChatMessage): void => {
    messages.update((list) => [...list, message]);
  };

  const updateMessage = (id: string, patch: (message: ChatMessage) => ChatMessage): void => {
    messages.update((list) => list.map((message) => (message.id === id ? patch(message) : message)));
  };

  const finishStreaming = (): void => {
    if (activeAssistantId) {
      const id = activeAssistantId;
      updateMessage(id, (message) => ({ ...message, streaming: false }));
    }
  };

  const handleEvent = (event: RunEvent): void => {
    statusText.set(null);
    switch (event.type) {
      case "message.delta":
        if (typeof event.text === "string") {
          deltaBuffer?.push(event.text);
        }
        break;
      case "run.completed":
        deltaBuffer?.flush();
        deltaBuffer = null;
        finishStreaming();
        running.set(false);
        currentRunId.set(null);
        break;
      case "run.error":
        deltaBuffer?.flush();
        deltaBuffer = null;
        finishStreaming();
        running.set(false);
        currentRunId.set(null);
        errorText.set(event.message ?? event.code ?? "运行失败");
        break;
      case "tool.call":
        appendMessage({
          id: `tool-call-${event.id ?? localId("call")}`,
          role: "tool",
          text: "",
          streaming: false,
          title: `tool.call ${event.name ?? "tool"}${event.id ? ` · ${event.id}` : ""}`,
          detail: formatDetail(event.args),
          collapsed: true,
        });
        break;
      case "tool.result":
        appendMessage({
          id: `tool-result-${event.id ?? localId("result")}`,
          role: "tool",
          text: "",
          streaming: false,
          title: `tool.result${event.id ? ` · ${event.id}` : ""}${event.isError ? " · 失败" : ""}`,
          detail: formatDetail(event.content),
          collapsed: true,
        });
        break;
      default:
        break;
    }
  };

  const stop = (): void => {
    const runId = currentRunId();
    deltaBuffer?.flush();
    deltaBuffer = null;
    finishStreaming();
    subscription?.close();
    subscription = null;
    activeAssistantId = null;
    running.set(false);
    currentRunId.set(null);
    statusText.set(null);
    if (runId) {
      cancelRun(runId).catch((error) => console.warn("cancelRun failed:", describeError(error)));
    }
  };

  const startRun = (runId: string, assistantId: string, token: string): void => {
    deltaBuffer = new DeltaBuffer((chunk) => {
      updateMessage(assistantId, (message) => ({ ...message, text: message.text + chunk }));
    });
    const sub = subscribeRun({
      runId,
      fromSeq: 0,
      token,
      onEvent: handleEvent,
      onError: (error) => console.warn("SSE error:", describeError(error)),
      onReconnect: ({ delayMs }) => {
        statusText.set(`连接中断，${Math.round(delayMs / 100) / 10}s 后重连…`);
      },
    });
    subscription = sub;
    sub.done.then(() => {
      if (subscription === sub) subscription = null;
      if (currentRunId() === runId && running()) {
        deltaBuffer?.flush();
        deltaBuffer = null;
        finishStreaming();
        activeAssistantId = null;
        running.set(false);
        currentRunId.set(null);
        statusText.set(null);
        errorText.set("事件流已断开");
      }
    });
  };

  const send = async (): Promise<void> => {
    const text = draft().trim();
    if (!text || running()) return;
    errorText.set(null);
    statusText.set(null);
    draft.set("");
    running.set(true);
    try {
      const token = await readToken();
      if (!token) throw new Error("未登录：Storage 中没有 auth.token");
      let sessionId = activeSessionId();
      if (!sessionId) {
        const created = await createSession(text.slice(0, 40));
        sessions.update((list) => [created, ...list]);
        sessionId = created.id;
        activeSessionId.set(created.id);
      }
      appendMessage({ id: localId("user"), role: "user", text, streaming: false });
      const run = await createRun(sessionId, text);
      const assistantId = localId("assistant");
      activeAssistantId = assistantId;
      appendMessage({ id: assistantId, role: "assistant", text: "", streaming: true });
      currentRunId.set(run.id);
      startRun(run.id, assistantId, token);
    } catch (error) {
      running.set(false);
      currentRunId.set(null);
      activeAssistantId = null;
      errorText.set(describeError(error));
    }
  };

  const newSession = async (): Promise<void> => {
    if (running()) stop();
    try {
      const created = await createSession();
      sessions.update((list) => [created, ...list]);
      activeSessionId.set(created.id);
      messages.set([]);
      errorText.set(null);
    } catch (error) {
      errorText.set(describeError(error));
    }
  };

  const selectSession = (id: string): void => {
    if (id === activeSessionId()) return;
    if (running()) stop();
    activeSessionId.set(id);
    messages.set([]);
    errorText.set(null);
    statusText.set(null);
  };

  const toggleTool = (id: string): void => {
    updateMessage(id, (message) => ({ ...message, collapsed: !message.collapsed }));
  };

  const loadSessions = async (): Promise<void> => {
    try {
      const list = await listSessions();
      sessions.set(list);
      if (!activeSessionId() && list.length > 0) activeSessionId.set(list[0].id);
    } catch (error) {
      errorText.set(describeError(error));
    }
  };
  loadSessions();

  cleanup(() => {
    deltaBuffer?.clear();
    deltaBuffer = null;
    subscription?.close();
    subscription = null;
  });

  return (
    <View class="flex-1 flex-row bg-background">
      <View class="w-64 border-r border-border bg-muted/30">
        <View class="flex-row items-center justify-between px-3 py-3">
          <Text class="text-base font-semibold text-foreground">会话</Text>
          <Button
            testID="new-session"
            onPress={newSession}
            class="rounded-(--radius) bg-primary px-3 py-1.5 active:bg-primary/90"
          >
            <Text class="text-sm text-primary-foreground">新会话</Text>
          </Button>
        </View>
        <List
          each={sessions()}
          keyExtractor={(session) => session.id}
          estimatedItemSize={44}
          style={{ flex: 1 }}
          empty={
            <View class="p-3">
              <Text class="text-sm text-muted-foreground">暂无会话</Text>
            </View>
          }
        >
          {(session) => (
            <View
              onPress={() => selectSession(session().id)}
              class={
                session().id === activeSessionId()
                  ? "bg-primary/10 px-3 py-2.5"
                  : "px-3 py-2.5 active:bg-muted"
              }
            >
              <Text class="text-sm text-foreground" style={{ numberOfLines: 1 }}>
                {session().title || session().id}
              </Text>
            </View>
          )}
        </List>
      </View>

      <View class="flex-1">
        <If when={errorText()}>
          {(message) => (
            <View class="flex-row items-center justify-between border-b border-destructive/30 bg-destructive/10 px-4 py-2">
              <Text class="flex-1 text-sm text-destructive">{message()}</Text>
              <Button
                testID="dismiss-error"
                onPress={() => errorText.set(null)}
                class="px-2 py-1"
              >
                <Text class="text-sm text-destructive">关闭</Text>
              </Button>
            </View>
          )}
        </If>
        <If when={statusText()}>
          {(status) => (
            <View class="border-b border-border bg-muted px-4 py-1.5">
              <Text class="text-xs text-muted-foreground">{status()}</Text>
            </View>
          )}
        </If>

        <List
          testID="messages"
          each={messages()}
          keyExtractor={(message) => message.id}
          estimatedItemSize={72}
          style={{ flex: 1 }}
          contentStyle={{ padding: 12, gap: 8 }}
          maintainVisibleContentPosition={{ autoscrollToBottomThreshold: 80 }}
          empty={
            <View class="items-center justify-center p-6">
              <Text class="text-sm text-muted-foreground">发送一条消息开始对话</Text>
            </View>
          }
        >
          {(message) => <MessageRow message={message} onToggleTool={toggleTool} />}
        </List>

        <View class="flex-row items-end gap-2 border-t border-border p-3">
          <Input
            testID="message-input"
            value={draft()}
            onChange={({ value }) => draft.set(value)}
            onSubmit={() => {
              void send();
            }}
            placeholder="输入消息，回车发送"
            returnKeyType="send"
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
            when={running()}
            else={
              <Button
                testID="send-message"
                onPress={() => {
                  void send();
                }}
                disabled={draft().trim().length === 0}
                class="rounded-(--radius) bg-primary px-4 py-2.5 active:bg-primary/90 disabled:opacity-50"
              >
                <Text class="text-sm text-primary-foreground">发送</Text>
              </Button>
            }
          >
            <Button
              testID="stop-run"
              onPress={stop}
              class="rounded-(--radius) bg-destructive px-4 py-2.5"
            >
              <Text class="text-sm text-primary-foreground">停止</Text>
            </Button>
          </If>
        </View>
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
