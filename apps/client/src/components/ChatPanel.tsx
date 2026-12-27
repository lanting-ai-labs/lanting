import { List, platform, Scroll, signal, Text, View } from "nsh";
import type { Accessor } from "nsh";
import { Button, Input, TextView } from "nsh/base";

import { getCitation, searchKnowledge } from "../api";
import type { Approval, Citation, RunTreeNode, SearchHit } from "../api";
import { describeError, formatScore, truncateText } from "../format";
import type { ChatMessage } from "../format";

export interface ChatPanelProps {
  title: Accessor<string | null>;
  messages: Accessor<ChatMessage[]>;
  draft: Accessor<string>;
  running: Accessor<boolean>;
  approvals: Accessor<Approval[]>;
  runTree: Accessor<RunTreeNode[]>;
  narrow: Accessor<boolean>;
  onDraftChange: (value: string) => void;
  onSend: () => void;
  onStop: () => void;
  onToggleTool: (id: string) => void;
  onDecideApproval: (id: string, decision: "approved" | "denied") => void;
  onExport?: () => void;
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
  const hits = signal<SearchHit[]>([]);
  const kbError = signal<string | null>(null);
  const kbSearching = signal(false);
  const kbSearched = signal(false);

  const searchDraft = async (): Promise<void> => {
    const query = props.draft().trim();
    if (!query) {
      kbError.set("请输入检索内容");
      return;
    }
    kbError.set(null);
    kbSearching.set(true);
    try {
      hits.set(await searchKnowledge(query, { topK: 10 }));
      kbSearched.set(true);
    } catch (error) {
      kbError.set(describeError(error));
    } finally {
      kbSearching.set(false);
    }
  };

  return (
    <View class="flex-1" style={{ paddingBottom: "env(keyboard-inset-height)" }}>
      <View class="flex-row items-center justify-between gap-2 border-b border-border px-3 py-2">
        <Text
          testID="chat-title"
          class="flex-1 text-sm font-semibold text-foreground"
          style={{ numberOfLines: 1 }}
        >
          {props.title() ?? "新会话"}
        </Text>
        <If when={Boolean(props.onExport && props.title())}>
          <Button
            testID="export-session"
            onPress={() => props.onExport?.()}
            class="rounded-(--radius) border border-border px-2 py-1 active:bg-muted"
          >
            <Text class="text-xs text-foreground">导出</Text>
          </Button>
        </If>
      </View>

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

      <If when={props.runTree().length > 1}>
        <View class="gap-1 border-t border-border px-3 py-2">
          <Text class="text-xs font-medium text-foreground">Agent 团队</Text>
          <Each of={props.runTree()} key={(node) => node.id}>
            {(node) => (
              <View
                testID={`run-tree-${node().id}`}
                class="flex-row items-center gap-2"
                style={{ paddingLeft: runTreeDepth(node(), props.runTree()) * 14 }}
              >
                <Text class="text-xs text-muted-foreground">
                  {node().parent_run_id ? "└" : "●"}
                </Text>
                <Text class="flex-1 text-xs text-foreground" style={{ numberOfLines: 1 }}>
                  {node().id}
                </Text>
                <Text class="text-xs text-muted-foreground">
                  {node().status} · {node().model}
                </Text>
              </View>
            )}
          </Each>
        </View>
      </If>

      <If when={props.approvals().some((approval) => approval.status === "pending")}>
        <View class="gap-2 border-t border-border px-3 py-2">
          <Each
            of={props.approvals().filter((approval) => approval.status === "pending")}
            key={(approval) => approval.id}
          >
            {(approval) => (
              <View
                testID={`approval-card-${approval().id}`}
                class="gap-2 rounded-(--radius) border border-primary/30 bg-primary/5 p-2"
              >
                <Text class="text-xs font-medium text-foreground">
                  需要审批：{approval().tool_name}
                </Text>
                <Text class="text-xs text-muted-foreground">
                  {truncateText(JSON.stringify(approval().args ?? {}), 240)}
                </Text>
                <View class="flex-row items-center gap-2">
                  <Button
                    testID={`approval-approve-${approval().id}`}
                    onPress={() => props.onDecideApproval(approval().id, "approved")}
                    class="rounded-(--radius) bg-primary px-3 py-1 active:bg-primary/90"
                  >
                    <Text class="text-xs text-primary-foreground">批准</Text>
                  </Button>
                  <Button
                    testID={`approval-deny-${approval().id}`}
                    onPress={() => props.onDecideApproval(approval().id, "denied")}
                    class="rounded-(--radius) border border-destructive/40 px-3 py-1 active:bg-destructive/10"
                  >
                    <Text class="text-xs text-destructive">拒绝</Text>
                  </Button>
                </View>
              </View>
            )}
          </Each>
        </View>
      </If>

      <If when={kbError() !== null || kbSearched()}>
        <View class="gap-1 border-t border-border px-3 py-2">
          <If when={kbError()}>
            {(text) => (
              <Text testID="chat-kb-error" class="text-xs text-destructive">
                {text()}
              </Text>
            )}
          </If>
          <If when={kbSearched() && hits().length === 0}>
            <Text class="text-xs text-muted-foreground">没有命中</Text>
          </If>
          <If when={hits().length > 0}>
            <Scroll style={{ maxHeight: 180 }} contentStyle={{ gap: 4 }}>
              <Each of={hits()} key={(hit) => hit.chunk_id}>
                {(hit) => <HitCard hit={hit} />}
              </Each>
            </Scroll>
          </If>
        </View>
      </If>

      <View class="flex-row items-center gap-2 border-t border-border px-3 py-2">
        <Button
          testID="chat-knowledge-search"
          onPress={() => {
            void searchDraft();
          }}
          disabled={kbSearching()}
          class="rounded-(--radius) border border-border px-2 py-1 active:bg-muted disabled:opacity-50"
        >
          <Text class="text-xs text-foreground">知识库检索</Text>
        </Button>
        <Text class="flex-1 text-xs text-muted-foreground" style={{ numberOfLines: 1 }}>
          用输入框内容检索知识库
        </Text>
      </View>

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

function runTreeDepth(node: RunTreeNode, nodes: RunTreeNode[]): number {
  let depth = 0;
  let parent = node.parent_run_id;
  const seen = new Set<string>();
  while (parent && !seen.has(parent) && depth < nodes.length) {
    seen.add(parent);
    const found = nodes.find((item) => item.id === parent);
    if (!found) break;
    depth += 1;
    parent = found.parent_run_id;
  }
  return depth;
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

function hitLocation(hit: Pick<SearchHit, "page" | "char_offset">): string {
  if (hit.page !== undefined && hit.page !== null) {
    return `第 ${hit.page} 页 · 偏移 ${hit.char_offset}`;
  }
  return `偏移 ${hit.char_offset}`;
}

function HitCard(props: { hit: Accessor<SearchHit> }) {
  const collapsed = signal(true);
  const source = signal<Citation | null>(null);
  const sourceError = signal<string | null>(null);
  const openSource = async (): Promise<void> => {
    sourceError.set(null);
    try {
      source.set(await getCitation(props.hit().chunk_id));
    } catch (error) {
      sourceError.set(describeError(error));
    }
  };
  return (
    <View
      testID={`chat-kb-hit-${props.hit().chunk_id}`}
      class="rounded-(--radius) border border-border bg-muted/40"
    >
      <View
        testID={`chat-kb-hit-header-${props.hit().chunk_id}`}
        onPress={() => collapsed.update((value) => !value)}
        class="flex-row items-center gap-2 px-2 py-1.5 active:bg-muted"
      >
        <Text class="text-xs text-muted-foreground">{collapsed() ? "▸" : "▾"}</Text>
        <Text class="flex-1 text-xs text-foreground" style={{ numberOfLines: 1 }}>
          {props.hit().document_name}
        </Text>
        <Text class="text-xs text-muted-foreground">{formatScore(props.hit().score)}</Text>
      </View>
      <If when={!collapsed()}>
        <View class="gap-1 border-t border-border px-2 py-1.5">
          <Text class="text-xs text-muted-foreground">{hitLocation(props.hit())}</Text>
          <Text
            testID={`chat-kb-hit-content-${props.hit().chunk_id}`}
            class="text-xs text-foreground"
          >
            {truncateText(props.hit().content, 240)}
          </Text>
          <Button
            testID={`chat-kb-source-${props.hit().chunk_id}`}
            onPress={() => {
              void openSource();
            }}
            class="self-start rounded-(--radius) border border-border px-2 py-1 active:bg-muted"
          >
            <Text class="text-xs text-primary">打开原文位置</Text>
          </Button>
          <If when={sourceError()}>
            {(text) => <Text class="text-xs text-destructive">{text()}</Text>}
          </If>
          <If when={source()}>
            {(citation) => (
              <View
                testID={`chat-kb-source-view-${props.hit().chunk_id}`}
                class="gap-1 rounded-(--radius) bg-background p-2"
              >
                <Text class="text-xs font-medium text-foreground">
                  {citation().document_name} · {hitLocation(citation())}
                </Text>
                <Text class="text-xs text-foreground">{citation().content}</Text>
              </View>
            )}
          </If>
        </View>
      </If>
    </View>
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
