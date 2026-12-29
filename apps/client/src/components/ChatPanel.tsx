import {
  Image,
  keymap,
  List,
  openUrl,
  platform,
  Scroll,
  signal,
  Text,
  Video,
  View,
  WebView,
} from "nsh";
import type { Accessor, WebViewRef } from "nsh";
import { AlertDialog, Button, Input, TextView } from "nsh/base";

import { callMcpAppTool, getCitation, searchKnowledge } from "../api";
import type {
  Agent,
  Approval,
  Citation,
  FeedbackRating,
  RunTreeNode,
  SearchHit,
  SessionParticipant,
  SessionReadCursor,
  UserFile,
} from "../api";
import { describeError, formatDetail, formatScore, truncateText } from "../format";
import type { ChatAttachment, ChatMessage, ChatSource } from "../format";
import { mcpAppDocument } from "../mcp-app";
import { FileLibraryPanel } from "./FileLibraryPanel";

export type ChatSendMode =
  | "chat"
  | "image"
  | "video"
  | "edit"
  | "search"
  | "study"
  | "code"
  | "shopping";

export interface QueuedChatMessage {
  id: string;
  text: string;
  attachments: ChatAttachment[];
  mode: ChatSendMode;
}

export interface ChatPanelProps {
  title: Accessor<string | null>;
  messages: Accessor<ChatMessage[]>;
  hasMoreMessages?: Accessor<boolean>;
  loadingMoreMessages?: Accessor<boolean>;
  draft: Accessor<string>;
  running: Accessor<boolean>;
  approvals: Accessor<Approval[]>;
  runTree: Accessor<RunTreeNode[]>;
  pendingAttachments: Accessor<ChatAttachment[]>;
  queuedMessages: Accessor<QueuedChatMessage[]>;
  feedback: Accessor<Record<string, FeedbackRating>>;
  prediction?: Accessor<string | null>;
  narrow: Accessor<boolean>;
  groupChat?: Accessor<boolean>;
  participants?: Accessor<SessionParticipant[]>;
  readCursors?: Accessor<SessionReadCursor[]>;
  activeProjectId?: string | null;
  agent?: Accessor<Agent | null>;
  branchCount?: number;
  branchIndex?: number;
  onBranchPrev?: () => void;
  onBranchNext?: () => void;
  onLoadMoreMessages?: () => void;
  onDraftChange: (value: string) => void;
  onAcceptPrediction?: () => void;
  onSend: () => void;
  onSendSearch?: () => void;
  onSendStudy?: () => void;
  onSendCode?: () => void;
  onSendShopping?: () => void;
  onSendImage?: () => void;
  onSendEditImage?: () => void;
  onSendVideo?: () => void;
  onStop: () => void;
  onToggleTool: (id: string) => void;
  onDecideApproval: (id: string, decision: "approved" | "denied") => void;
  onExport?: () => void;
  onShare?: () => void;
  onOpenCanvas?: () => void;
  onPickFiles: () => void;
  onPickImages: () => void;
  onPickAudio?: () => void;
  onPickVideo?: () => void;
  onAttachLibraryFile?: (file: UserFile) => void;
  onRemoveAttachment: (index: number) => void;
  onRemoveQueued: (id: string) => void;
  onResumeQueue: () => void;
  onCopyMessage?: (message: ChatMessage) => void;
  onEditMessage?: (message: ChatMessage) => void;
  onRegenerate?: (message: ChatMessage) => void;
  onFeedback?: (message: ChatMessage, rating: FeedbackRating) => void;
  onSaveArtifact?: (message: ChatMessage) => void;
  onDownloadFile?: (fileId: string, name: string) => void;
  onSpeakMessage?: (message: ChatMessage) => void;
  onToggleVoice?: () => void;
  onOpenMcpAccounts?: () => void;
  dictationActive?: Accessor<boolean>;
  dictationStarting?: Accessor<boolean>;
  dictationStopping?: Accessor<boolean>;
  dictationError?: Accessor<string | null>;
  onToggleDictation?: () => void;
  onCancelDictation?: () => void;
  onOpenPrompts?: () => void;
}

const keyboardDismissMode =
  platform.select<"none" | "on-drag" | "interactive">({
    ios: "interactive",
    android: "on-drag",
    default: "on-drag",
  }) ?? "on-drag";

const returnKeyType =
  platform.select<"send" | "done">({ ios: "send", android: "done", default: "send" }) ?? "send";

const showPredictionKey =
  platform.select<boolean>({ ios: false, android: false, default: true }) ?? true;

function PredictionShortcut(props: { onAccept: () => void }) {
  keymap.bind("tab", () => props.onAccept(), { when: "always", overFocused: true });
  if (!showPredictionKey) {
    keymap.bind("space", () => props.onAccept(), { when: "always", overFocused: true });
  }
  return <View style={{ width: 0, height: 0 }} />;
}

function groupReadReceipt(
  messages: ChatMessage[],
  participants: SessionParticipant[],
  cursors: SessionReadCursor[],
): string | null {
  const latest = [...messages]
    .reverse()
    .find((message) => message.role === "user" || message.role === "assistant");
  const latestId = latest?.messageId;
  const participantIds = new Set(participants.map((participant) => participant.user_id));
  if (!latestId || participantIds.size === 0 || cursors.length === 0) return null;
  const readers = new Set(
    cursors
      .filter(
        (cursor) =>
          participantIds.has(cursor.user_id) &&
          cursor.last_read_message_id === latestId,
      )
      .map((cursor) => cursor.user_id),
  );
  return `已读 ${readers.size}/${participantIds.size}`;
}

export function ChatPanel(props: ChatPanelProps) {
  const hits = signal<SearchHit[]>([]);
  const kbError = signal<string | null>(null);
  const kbSearching = signal(false);
  const kbSearched = signal(false);
  const libraryOpen = signal(false);
  const readReceipt = (): string | null =>
    props.groupChat?.()
      ? groupReadReceipt(
          props.messages(),
          props.participants?.() ?? [],
          props.readCursors?.() ?? [],
        )
      : null;

  const searchDraft = async (): Promise<void> => {
    const query = props.draft().trim();
    if (!query) {
      kbError.set("请输入检索内容");
      return;
    }
    kbError.set(null);
    kbSearching.set(true);
    try {
      hits.set(
        await searchKnowledge(query, {
          topK: 10,
          projectId: props.activeProjectId ?? undefined,
        }),
      );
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
        <If when={props.groupChat?.() ?? false}>
          <Text
            testID="group-chat-badge"
            class="rounded-(--radius) bg-primary/10 px-2 py-0.5 text-[11px] text-primary"
          >
            群聊 · {props.participants?.().length ?? 0} 人
          </Text>
          <If when={readReceipt() !== null}>
            <Text
              testID="group-chat-read-count"
              class="rounded-(--radius) bg-muted px-2 py-0.5 text-[11px] text-muted-foreground"
            >
              {readReceipt()}
            </Text>
          </If>
        </If>
        <View class="flex-row items-center gap-1">
          <If when={Boolean(props.onOpenPrompts)}>
            <Button
              testID="prompt-library"
              onPress={() => props.onOpenPrompts?.()}
              class="rounded-(--radius) border border-border px-2 py-1 active:bg-muted"
            >
              <Text class="text-xs text-foreground">提示词</Text>
            </Button>
          </If>
          <If when={Boolean(props.onOpenMcpAccounts)}>
            <Button
              testID="open-mcp-accounts"
              onPress={() => props.onOpenMcpAccounts?.()}
              class="rounded-(--radius) border border-border px-2 py-1 active:bg-muted"
            >
              <Text class="text-xs text-foreground">连接器</Text>
            </Button>
          </If>
          <If when={Boolean(props.onToggleVoice)}>
            <Button
              testID="voice-mode"
              onPress={() => props.onToggleVoice?.()}
              class="rounded-(--radius) border border-border px-2 py-1 active:bg-muted"
            >
              <Text class="text-xs text-foreground">语音</Text>
            </Button>
          </If>
          <If when={Boolean(props.onOpenCanvas && props.title())}>
            <Button
              testID="open-canvas"
              onPress={() => props.onOpenCanvas?.()}
              class="rounded-(--radius) border border-border px-2 py-1 active:bg-muted"
            >
              <Text class="text-xs text-foreground">画布</Text>
            </Button>
          </If>
          <If when={Boolean(props.onShare && props.title())}>
            <Button
              testID="share-session"
              onPress={() => props.onShare?.()}
              class="rounded-(--radius) border border-border px-2 py-1 active:bg-muted"
            >
              <Text class="text-xs text-foreground">分享</Text>
            </Button>
          </If>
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
      </View>

      <If when={(props.branchCount ?? 0) > 1}>
        <View class="flex-row items-center gap-2 border-b border-border bg-muted/20 px-3 py-1">
          <Button
            testID="branch-prev"
            onPress={() => props.onBranchPrev?.()}
            class="rounded-(--radius) px-2 py-0.5 active:bg-muted"
          >
            <Text class="text-xs text-foreground">‹</Text>
          </Button>
          <Text testID="branch-indicator" class="text-xs text-muted-foreground">
            分支 {(props.branchIndex ?? 0) + 1}/{(props.branchCount ?? 0)}
          </Text>
          <Button
            testID="branch-next"
            onPress={() => props.onBranchNext?.()}
            class="rounded-(--radius) px-2 py-0.5 active:bg-muted"
          >
            <Text class="text-xs text-foreground">›</Text>
          </Button>
        </View>
      </If>

      <If when={props.hasMoreMessages?.() ?? false}>
        <View class="items-center border-b border-border bg-muted/20 px-3 py-1.5">
          <Button
            testID="load-older-messages"
            disabled={props.loadingMoreMessages?.() ?? false}
            onPress={() => props.onLoadMoreMessages?.()}
            class="rounded-(--radius) border border-border bg-background px-3 py-1 active:bg-muted disabled:opacity-50"
          >
            <Text class="text-xs text-foreground">
              {(props.loadingMoreMessages?.() ?? false) ? "加载中…" : "加载更早消息"}
            </Text>
          </Button>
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
          <View class="items-center justify-center gap-3 p-6">
            <If when={props.agent?.()}>
              {(agent) => (
                <View class="items-center gap-2">
                  <Text class="text-sm font-medium text-foreground">
                    {agent()?.name}
                  </Text>
                  <If when={agent()?.description}>
                    <Text class="text-center text-xs text-muted-foreground">
                      {agent()?.description}
                    </Text>
                  </If>
                  <If when={(agent()?.conversation_starters?.length ?? 0) > 0}>
                    <View class="mt-2 flex-row flex-wrap justify-center gap-2">
                      <Each
                        of={agent()?.conversation_starters ?? []}
                        key={(starter) => starter}
                      >
                        {(starter) => (
                          <Button
                            onPress={() => {
                              props.onDraftChange(starter());
                              props.onSend();
                            }}
                            class="rounded-(--radius) border border-border px-3 py-1.5 active:bg-muted"
                          >
                            <Text class="text-xs text-foreground">{starter()}</Text>
                          </Button>
                        )}
                      </Each>
                    </View>
                  </If>
                </View>
              )}
            </If>
            <Text class="text-sm text-muted-foreground">发送一条消息开始对话</Text>
          </View>
        }
      >
        {(message) => (
          <MessageRow
            message={message}
            feedback={props.feedback}
            onToggleTool={props.onToggleTool}
            onCopyMessage={props.onCopyMessage}
            onEditMessage={props.onEditMessage}
            onRegenerate={props.onRegenerate}
            onFeedback={props.onFeedback}
            onSaveArtifact={props.onSaveArtifact}
            onDownloadFile={props.onDownloadFile}
            onSpeakMessage={props.onSpeakMessage}
          />
        )}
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

      <If when={libraryOpen()}>
        <View class="border-t border-border bg-muted/20 p-3">
          <FileLibraryPanel
            compact
            onAttach={(file) => {
              props.onAttachLibraryFile?.(file);
              libraryOpen.set(false);
            }}
          />
        </View>
      </If>

      <If when={props.pendingAttachments().length > 0}>
        <View class="flex-row flex-wrap gap-2 border-t border-border px-3 py-2">
          <Each
            of={props.pendingAttachments()}
            key={(attachment, index) => `${attachment.name}-${index}`}
          >
            {(attachment, index) => (
              <View
                testID={`pending-attachment-${index()}`}
                class="flex-row items-center gap-2 rounded-(--radius) border border-border bg-muted/40 px-2 py-1.5"
              >
                <If when={attachment().type === "image" && Boolean(attachment().url)}>
                  <Image
                    src={attachment().url}
                    style={{ width: 36, height: 36, borderRadius: 4 }}
                  />
                </If>
                <View style={{ maxWidth: 180 }}>
                  <Text class="text-xs text-foreground" style={{ numberOfLines: 1 }}>
                    {attachment().name}
                  </Text>
                  <Text class="text-[11px] text-muted-foreground">
                    {attachment().type === "image"
                      ? "图片"
                      : attachment().type === "file"
                        ? "文件库"
                        : attachment().type === "document"
                          ? "PDF / Office"
                          : attachment().type === "audio"
                            ? "音频"
                            : attachment().type === "video"
                              ? "视频"
                              : "文本文件"}
                  </Text>
                </View>
                <Button
                  testID={`remove-attachment-${index()}`}
                  onPress={() => props.onRemoveAttachment(index())}
                  class="rounded-(--radius) px-1.5 py-0.5 active:bg-muted"
                >
                  <Text class="text-xs text-destructive">移除</Text>
                </Button>
              </View>
            )}
          </Each>
        </View>
      </If>

      <If when={props.queuedMessages().length > 0}>
        <View
          testID="message-queue"
          class="gap-2 border-t border-border bg-muted/20 px-3 py-2"
        >
          <View class="flex-row items-center justify-between gap-2">
            <Text class="text-xs font-medium text-foreground">
              待发送 · {props.queuedMessages().length}
            </Text>
            <If when={!props.running()}>
              <Button
                testID="resume-queue"
                onPress={props.onResumeQueue}
                class="rounded-(--radius) bg-primary px-2 py-1 active:bg-primary/90"
              >
                <Text class="text-[11px] text-primary-foreground">继续发送</Text>
              </Button>
            </If>
          </View>
          <Each of={props.queuedMessages()} key={(item) => item.id}>
            {(item) => (
              <View
                testID={`queued-message-${item().id}`}
                class="flex-row items-center gap-2 rounded-(--radius) border border-border bg-background px-2 py-1.5"
              >
                <Text
                  class="flex-1 text-xs text-foreground"
                  style={{ numberOfLines: 1 }}
                >
                  {queuePreview(item())}
                </Text>
                <Button
                  testID={`remove-queued-${item().id}`}
                  onPress={() => props.onRemoveQueued(item().id)}
                  class="rounded-(--radius) px-1.5 py-0.5 active:bg-muted"
                >
                  <Text class="text-[11px] text-destructive">移除</Text>
                </Button>
              </View>
            )}
          </Each>
        </View>
      </If>

      <If
        when={
          Boolean(props.prediction?.()) &&
          Boolean(props.onAcceptPrediction) &&
          props.draft().trim().length === 0 &&
          props.pendingAttachments().length === 0 &&
          !props.running()
        }
      >
        <View class="border-t border-border bg-muted/20 px-3 py-2">
          <Button
            testID="accept-prediction"
            onPress={() => props.onAcceptPrediction?.()}
            class="flex-row items-center justify-between gap-2 rounded-(--radius) border border-border bg-background px-3 py-2 active:bg-muted"
          >
            <Text
              testID="composer-prediction"
              class="flex-1 text-xs text-foreground"
              style={{ numberOfLines: 2 }}
            >
              {props.prediction?.()}
            </Text>
            <Text class="text-[11px] text-muted-foreground">
              {showPredictionKey ? "Tab" : "填入"}
            </Text>
          </Button>
          <PredictionShortcut onAccept={() => props.onAcceptPrediction?.()} />
        </View>
      </If>

      <If
        when={
          Boolean(props.dictationActive?.()) ||
          Boolean(props.dictationStarting?.()) ||
          Boolean(props.dictationError?.())
        }
      >
        <View class="border-t border-border bg-muted/20 px-3 py-1.5">
          <Text
            testID="composer-dictation-status"
            class={
              props.dictationError?.()
                ? "text-xs text-destructive"
                : "text-xs text-muted-foreground"
            }
          >
            {props.dictationError?.() ||
              (props.dictationStarting?.()
                ? "正在启动听写…"
                : props.dictationStopping?.()
                  ? "正在完成听写…"
                  : "正在听写…")}
          </Text>
        </View>
      </If>

      <View class="flex-row flex-wrap items-end gap-2 border-t border-border p-3">
        <Button
          testID="attach-file"
          onPress={props.onPickFiles}
          class="rounded-(--radius) border border-border px-2 py-2.5 active:bg-muted"
        >
          <Text class="text-xs text-foreground">文件</Text>
        </Button>
        <If when={Boolean(props.onAttachLibraryFile)}>
          <Button
            testID="open-file-library"
            onPress={() => libraryOpen.update((value) => !value)}
            class="rounded-(--radius) border border-border px-2 py-2.5 active:bg-muted"
          >
            <Text class="text-xs text-foreground">文件库</Text>
          </Button>
        </If>
        <Button
          testID="attach-image"
          onPress={props.onPickImages}
          class="rounded-(--radius) border border-border px-2 py-2.5 active:bg-muted"
        >
          <Text class="text-xs text-foreground">图片</Text>
        </Button>
        <If when={Boolean(props.onPickAudio)}>
          <Button
            testID="attach-audio"
            onPress={() => props.onPickAudio?.()}
            class="rounded-(--radius) border border-border px-2 py-2.5 active:bg-muted"
          >
            <Text class="text-xs text-foreground">音频</Text>
          </Button>
        </If>
        <If when={Boolean(props.onPickVideo)}>
          <Button
            testID="attach-video"
            onPress={() => props.onPickVideo?.()}
            class="rounded-(--radius) border border-border px-2 py-2.5 active:bg-muted"
          >
            <Text class="text-xs text-foreground">视频文件</Text>
          </Button>
        </If>
        <If when={Boolean(props.onSendSearch)}>
          <Button
            testID="search-mode"
            onPress={() => props.onSendSearch?.()}
            disabled={props.draft().trim().length === 0}
            class="rounded-(--radius) border border-border px-2 py-2.5 active:bg-muted disabled:opacity-50"
          >
            <Text class="text-xs text-foreground">搜索</Text>
          </Button>
        </If>
        <If when={Boolean(props.onSendStudy)}>
          <Button
            testID="study-mode"
            onPress={() => props.onSendStudy?.()}
            disabled={props.draft().trim().length === 0}
            class="rounded-(--radius) border border-border px-2 py-2.5 active:bg-muted disabled:opacity-50"
          >
            <Text class="text-xs text-foreground">学习</Text>
          </Button>
        </If>
        <If when={Boolean(props.onSendCode)}>
          <Button
            testID="code-mode"
            onPress={() => props.onSendCode?.()}
            disabled={props.draft().trim().length === 0}
            class="rounded-(--radius) border border-border px-2 py-2.5 active:bg-muted disabled:opacity-50"
          >
            <Text class="text-xs text-foreground">代码</Text>
          </Button>
        </If>
        <If when={Boolean(props.onSendShopping)}>
          <Button
            testID="shopping-mode"
            onPress={() => props.onSendShopping?.()}
            disabled={props.draft().trim().length === 0}
            class="rounded-(--radius) border border-border px-2 py-2.5 active:bg-muted disabled:opacity-50"
          >
            <Text class="text-xs text-foreground">购物</Text>
          </Button>
        </If>
        <If when={Boolean(props.onSendImage)}>
          <Button
            testID="generate-image"
            onPress={() => props.onSendImage?.()}
            disabled={props.draft().trim().length === 0}
            class="rounded-(--radius) border border-border px-2 py-2.5 active:bg-muted disabled:opacity-50"
          >
            <Text class="text-xs text-foreground">生图</Text>
          </Button>
        </If>
        <If when={Boolean(props.onSendEditImage)}>
          <Button
            testID="edit-image"
            onPress={() => props.onSendEditImage?.()}
            disabled={props.draft().trim().length === 0}
            class="rounded-(--radius) border border-border px-2 py-2.5 active:bg-muted disabled:opacity-50"
          >
            <Text class="text-xs text-foreground">改图</Text>
          </Button>
        </If>
        <If when={Boolean(props.onSendVideo)}>
          <Button
            testID="generate-video"
            onPress={() => props.onSendVideo?.()}
            disabled={props.draft().trim().length === 0}
            class="rounded-(--radius) border border-border px-2 py-2.5 active:bg-muted disabled:opacity-50"
          >
            <Text class="text-xs text-foreground">视频</Text>
          </Button>
        </If>
        <Input
          testID="message-input"
          value={props.draft()}
          onChange={({ value }) => props.onDraftChange(value)}
          onSubmit={() => props.onSend()}
          placeholder={props.running() ? "输入消息并排队，回车发送" : "输入消息，回车发送"}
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
        <If when={Boolean(props.onToggleDictation)}>
          <Button
            testID="composer-dictation"
            onPress={() => props.onToggleDictation?.()}
            disabled={
              (props.dictationStarting?.() ?? false) ||
              (props.dictationStopping?.() ?? false)
            }
            class={
              props.dictationActive?.()
                ? "rounded-(--radius) bg-destructive px-2.5 py-2.5 active:bg-destructive/90 disabled:opacity-50"
                : "rounded-(--radius) border border-border px-2.5 py-2.5 active:bg-muted disabled:opacity-50"
            }
          >
            <Text
              class={
                props.dictationActive?.()
                  ? "text-xs text-primary-foreground"
                  : "text-xs text-foreground"
              }
            >
              {props.dictationStarting?.()
                ? "准备中"
                : props.dictationStopping?.()
                  ? "完成中"
                  : props.dictationActive?.()
                    ? "停止"
                    : "听写"}
            </Text>
          </Button>
        </If>
        <If
          when={
            (Boolean(props.dictationActive?.()) ||
              Boolean(props.dictationStarting?.())) &&
            Boolean(props.onCancelDictation)
          }
        >
          <Button
            testID="composer-dictation-cancel"
            onPress={() => props.onCancelDictation?.()}
            class="rounded-(--radius) border border-border px-2.5 py-2.5 active:bg-muted"
          >
            <Text class="text-xs text-foreground">取消</Text>
          </Button>
        </If>
        <If
          when={props.running()}
          else={
            <Button
              testID="send-message"
              onPress={() => props.onSend()}
              disabled={
                props.draft().trim().length === 0 &&
                props.pendingAttachments().length === 0
              }
              class="rounded-(--radius) bg-primary px-4 py-2.5 active:bg-primary/90 disabled:opacity-50"
            >
              <Text class="text-sm text-primary-foreground">发送</Text>
            </Button>
          }
        >
          <View class="flex-row items-center gap-1">
            <If
              when={
                props.draft().trim().length > 0 ||
                props.pendingAttachments().length > 0
              }
            >
              <Button
                testID="queue-message"
                onPress={() => props.onSend()}
                class="rounded-(--radius) bg-primary px-3 py-2.5 active:bg-primary/90"
              >
                <Text class="text-xs text-primary-foreground">排队</Text>
              </Button>
            </If>
            <Button
              testID="stop-run"
              onPress={props.onStop}
              class="rounded-(--radius) bg-destructive px-4 py-2.5"
            >
              <Text class="text-sm text-primary-foreground">停止</Text>
            </Button>
          </View>
        </If>
      </View>
    </View>
  );
}

function queuePreview(item: QueuedChatMessage): string {
  const label =
    item.mode === "image"
      ? "生图"
      : item.mode === "edit"
        ? "改图"
        : item.mode === "video"
          ? "视频"
          : item.mode === "search"
            ? "搜索"
            : item.mode === "study"
              ? "学习"
              : item.mode === "code"
                ? "代码"
                : item.mode === "shopping"
                  ? "购物"
                  : "对话";
  const body = item.text || item.attachments[0]?.name || "附件消息";
  const extra = item.attachments.length > 0 ? ` · ${item.attachments.length} 个附件` : "";
  return `${label} · ${truncateText(body, 90)}${extra}`;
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

function MessageRow(props: {
  message: () => ChatMessage;
  feedback: Accessor<Record<string, FeedbackRating>>;
  onToggleTool: (id: string) => void;
  onCopyMessage?: (message: ChatMessage) => void;
  onEditMessage?: (message: ChatMessage) => void;
  onRegenerate?: (message: ChatMessage) => void;
  onFeedback?: (message: ChatMessage, rating: FeedbackRating) => void;
  onSaveArtifact?: (message: ChatMessage) => void;
  onDownloadFile?: (fileId: string, name: string) => void;
  onSpeakMessage?: (message: ChatMessage) => void;
}) {
  const currentRating = (): FeedbackRating | undefined => {
    const messageId = props.message().messageId;
    return messageId ? props.feedback()[messageId] : undefined;
  };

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
            <If when={Boolean(props.message().authorName)}>
              <Text
                testID={`message-author-${props.message().messageId ?? props.message().id}`}
                class="mb-1 text-[11px] text-muted-foreground"
              >
                {props.message().authorName}
              </Text>
            </If>
            <If when={(props.message().attachments?.length ?? 0) > 0}>
              <View class="mb-2 flex-row flex-wrap gap-2">
                <Each
                  of={props.message().attachments ?? []}
                  key={(attachment, index) => `${attachment.name}-${index}`}
                >
                  {(attachment) => (
                    <View class="overflow-hidden rounded-(--radius) border border-border bg-background">
                      <If
                        when={
                          attachment().type === "image" && Boolean(attachment().url)
                        }
                      >
                        <Image
                          src={attachment().url}
                          style={{ width: 160, height: 120 }}
                        />
                      </If>
                      <If
                        when={
                          attachment().type === "video" && Boolean(attachment().url)
                        }
                      >
                        <Video
                          src={attachment().url ?? ""}
                          controls
                          style={{ width: 280, height: 158 }}
                        />
                      </If>
                      <Text
                        class="px-2 py-1 text-[11px] text-muted-foreground"
                        style={{ numberOfLines: 1 }}
                      >
                        {attachment().name}
                      </Text>
                      <If
                        when={
                          (attachment().type === "file" ||
                            attachment().type === "document") &&
                          Boolean(attachment().fileId)
                        }
                      >
                        <Button
                          testID={`download-attachment-${attachment().fileId}`}
                          onPress={() => {
                            const fileId = attachment().fileId;
                            if (fileId) {
                              props.onDownloadFile?.(fileId, attachment().name);
                            }
                          }}
                          class="mx-2 mb-2 rounded-(--radius) border border-border px-2 py-1 active:bg-muted"
                        >
                          <Text class="text-[11px] text-foreground">下载</Text>
                        </Button>
                      </If>
                    </View>
                  )}
                </Each>
              </View>
            </If>
            <TextView
              markdown={props.message().text}
              options={{ streaming: props.message().streaming }}
              selectable
              class={props.message().role === "user" ? "text-sm text-foreground" : "text-foreground"}
            />
            <If when={Boolean(props.message().messageId && !props.message().streaming)}>
              <View class="mt-1.5 flex-row flex-wrap items-center gap-1">
                <If when={Boolean(props.message().text)}>
                  <Button
                    testID={`copy-message-${props.message().messageId ?? props.message().id}`}
                    onPress={() => props.onCopyMessage?.(props.message())}
                    class="rounded-(--radius) px-1.5 py-0.5 active:bg-muted"
                  >
                    <Text class="text-[11px] text-muted-foreground">复制</Text>
                  </Button>
                </If>
                <If when={props.message().role === "user" && Boolean(props.onEditMessage)}>
                  <Button
                    testID={`edit-message-${props.message().messageId ?? props.message().id}`}
                    onPress={() => props.onEditMessage?.(props.message())}
                    class="rounded-(--radius) px-1.5 py-0.5 active:bg-muted"
                  >
                    <Text class="text-[11px] text-muted-foreground">编辑</Text>
                  </Button>
                </If>
                <If
                  when={
                    props.message().role === "assistant" &&
                    Boolean(props.onRegenerate)
                  }
                >
                  <Button
                    testID={`regenerate-message-${props.message().messageId ?? props.message().id}`}
                    onPress={() => props.onRegenerate?.(props.message())}
                    class="rounded-(--radius) px-1.5 py-0.5 active:bg-muted"
                  >
                    <Text class="text-[11px] text-muted-foreground">重新生成</Text>
                  </Button>
                </If>
                <If
                  when={
                    props.message().role === "assistant" &&
                    Boolean(props.message().text) &&
                    Boolean(props.onSpeakMessage)
                  }
                >
                  <Button
                    testID={`speak-message-${props.message().messageId ?? props.message().id}`}
                    onPress={() => props.onSpeakMessage?.(props.message())}
                    class="rounded-(--radius) px-1.5 py-0.5 active:bg-muted"
                  >
                    <Text class="text-[11px] text-muted-foreground">朗读</Text>
                  </Button>
                </If>
                <If
                  when={
                    props.message().role === "assistant" &&
                    Boolean(props.message().text) &&
                    Boolean(props.onSaveArtifact)
                  }
                >
                  <Button
                    testID={`canvas-message-${props.message().messageId ?? props.message().id}`}
                    onPress={() => props.onSaveArtifact?.(props.message())}
                    class="rounded-(--radius) px-1.5 py-0.5 active:bg-muted"
                  >
                    <Text class="text-[11px] text-muted-foreground">画布</Text>
                  </Button>
                </If>
                <If
                  when={
                    props.message().role === "assistant" &&
                    Boolean(props.onFeedback)
                  }
                >
                  <Button
                    testID={`feedback-up-${props.message().messageId ?? props.message().id}`}
                    onPress={() => props.onFeedback?.(props.message(), "up")}
                    class={
                      currentRating() === "up"
                        ? "rounded-(--radius) bg-primary/10 px-1.5 py-0.5 active:bg-primary/20"
                        : "rounded-(--radius) px-1.5 py-0.5 active:bg-muted"
                    }
                  >
                    <Text class="text-[11px] text-muted-foreground">赞</Text>
                  </Button>
                  <Button
                    testID={`feedback-down-${props.message().messageId ?? props.message().id}`}
                    onPress={() => props.onFeedback?.(props.message(), "down")}
                    class={
                      currentRating() === "down"
                        ? "rounded-(--radius) bg-destructive/10 px-1.5 py-0.5 active:bg-destructive/20"
                        : "rounded-(--radius) px-1.5 py-0.5 active:bg-muted"
                    }
                  >
                    <Text class="text-[11px] text-muted-foreground">踩</Text>
                  </Button>
                </If>
              </View>
            </If>
          </View>
        </View>
      }
    >
      <If
        when={(props.message().sources?.length ?? 0) > 0}
        else={<ToolRow message={props.message} onToggle={props.onToggleTool} />}
      >
        <SourcesRow message={props.message} />
      </If>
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
  const appMessage = signal<string | null>(null);
  let webView: WebViewRef | null = null;

  const respondApp = (
    id: string,
    response: { result?: unknown; error?: { code: number; message: string } },
  ): void => {
    webView?.postMessage(
      JSON.stringify({
        type: "mcp-app/response",
        id,
        ...response,
      }),
    );
  };

  const callWidgetTool = async (
    requestId: string,
    name: string,
    args: Record<string, unknown>,
  ): Promise<void> => {
    const policy = props.message().app?.ui?.approvalPolicy ?? "ask";
    if (policy === "deny") {
      respondApp(requestId, {
        error: {
          code: -32003,
          message: "MCP App tool calls are disabled by policy",
        },
      });
      appMessage.set("该 Widget 工具调用已被策略禁止");
      return;
    }
    let approved = false;
    if (policy === "ask") {
      const result = await AlertDialog.show({
        title: "允许 Widget 调用工具？",
        description: name,
        actions: [
          { id: "cancel", label: "拒绝", role: "cancel" },
          { id: "approve", label: "允许", role: "default" },
        ],
      });
      if (result.action !== "approve") {
        respondApp(requestId, {
          error: { code: -32001, message: "User denied the MCP App tool call" },
        });
        appMessage.set("已拒绝 Widget 工具调用");
        return;
      }
      approved = true;
    }
    appMessage.set(`正在调用 ${name}…`);
    try {
      const result = await callMcpAppTool({ name, arguments: args, approved });
      respondApp(requestId, { result });
      appMessage.set("Widget 工具调用完成");
    } catch (error) {
      const message = describeError(error);
      respondApp(requestId, {
        error: { code: -32000, message },
      });
      appMessage.set(message);
    }
  };

  const handleAppMessage = (data: string): void => {
    try {
      const event = JSON.parse(data) as {
        type?: unknown;
        id?: unknown;
        url?: unknown;
        message?: { method?: unknown; params?: unknown };
      };
      if (
        event.type === "mcp-app/open-link" &&
        typeof event.url === "string" &&
        /^https:\/\//i.test(event.url)
      ) {
        appMessage.set("正在打开链接…");
        void openUrl(event.url).catch(() => appMessage.set("无法打开链接"));
        return;
      }
      if (event.type === "mcp-app/request") {
        const method =
          typeof event.message?.method === "string"
            ? event.message.method
            : "unknown";
        if (
          method === "tools/call" &&
          typeof event.id === "string"
        ) {
          const params =
            event.message?.params &&
            typeof event.message.params === "object" &&
            !Array.isArray(event.message.params)
              ? (event.message.params as Record<string, unknown>)
              : {};
          const name =
            typeof params.name === "string" ? params.name.trim() : "";
          const args =
            params.arguments &&
            typeof params.arguments === "object" &&
            !Array.isArray(params.arguments)
              ? (params.arguments as Record<string, unknown>)
              : {};
          if (!name) {
            respondApp(event.id, {
              error: {
                code: -32602,
                message: "MCP App tool name is missing",
              },
            });
            appMessage.set("Widget 工具名无效");
            return;
          }
          void callWidgetTool(event.id, name, args);
          return;
        }
        if (typeof event.id === "string") {
          respondApp(event.id, {
            error: {
              code: -32601,
              message: `Unsupported MCP App request: ${method}`,
            },
          });
        }
        appMessage.set(`Widget 请求：${method}`);
        return;
      }
      if (
        event.type === "mcp-app/notification" &&
        typeof event.message?.method === "string"
      ) {
        appMessage.set(`Widget 通知：${event.message.method}`);
      }
    } catch {
      appMessage.set(truncateText(data, 200));
    }
  };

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
        <View class="gap-2 border-t border-border px-3 py-2">
          <If when={Boolean(props.message().detail)}>
            <Text class="text-xs text-foreground">{props.message().detail ?? ""}</Text>
          </If>
          <If when={Boolean(props.message().app?.ui?.html)}>
            <View
              testID={`tool-app-widget-${props.message().id}`}
              class="gap-1 rounded-(--radius) bg-background p-2"
            >
              <View
                style={{ height: 320 }}
                class="overflow-hidden rounded-(--radius) border border-border bg-background"
              >
                <WebView
                  ref={(ref) => {
                    webView = ref;
                  }}
                  testID={`tool-app-webview-${props.message().id}`}
                  html={mcpAppDocument(props.message().app!.ui!)}
                  incognito
                  allowNavigation={[]}
                  javaScriptEnabled
                  scrollable
                  onMessage={(event) => handleAppMessage(event.data)}
                  style={{ flex: 1 }}
                />
              </View>
              <If when={appMessage()}>
                {(text) => (
                  <Text
                    testID={`tool-app-message-${props.message().id}`}
                    class="text-[11px] text-muted-foreground"
                  >
                    {text()}
                  </Text>
                )}
              </If>
            </View>
          </If>
          <If when={props.message().app?.structured !== undefined}>
            <View
              testID={`tool-app-${props.message().id}`}
              class="gap-1 rounded-(--radius) bg-background p-2"
            >
              <Text class="text-[11px] font-medium text-muted-foreground">结构化结果</Text>
              <Text class="text-xs text-foreground">
                {formatDetail(props.message().app?.structured)}
              </Text>
            </View>
          </If>
          <Each
            of={props.message().app?.resources ?? []}
            key={(resource, index) => `${resource.uri}-${index}`}
          >
            {(resource, index) => (
              <Button
                testID={`tool-resource-${props.message().id}-${index()}`}
                onPress={() => {
                  void openUrl(resource().uri).catch(() => {});
                }}
                class="rounded-(--radius) border border-border px-2 py-1 text-left active:bg-muted"
              >
                <Text class="text-xs text-primary">{resource().name || resource().uri}</Text>
                <Text class="text-[11px] text-muted-foreground" style={{ numberOfLines: 1 }}>
                  {resource().description || resource().uri}
                </Text>
              </Button>
            )}
          </Each>
        </View>
      </If>
    </View>
  );
}

function SourcesRow(props: { message: () => ChatMessage }) {
  const sources = (): ChatSource[] => props.message().sources ?? [];
  return (
    <View
      testID={`sources-${props.message().id}`}
      class="rounded-(--radius) border border-border bg-muted/30 p-2"
    >
      <Text class="mb-1 text-xs font-medium text-foreground">
        来源（{sources().length}）
      </Text>
      <View class="gap-1">
        <Each of={sources()} key={(source, index) => `${source.url}-${index}`}>
          {(source, index) => (
            <Button
              testID={`source-link-${props.message().id}-${index()}`}
              onPress={() => {
                void openUrl(source().url).catch(() => {});
              }}
              class="rounded-(--radius) px-1.5 py-1 active:bg-muted"
            >
              <Text class="text-xs text-primary" style={{ numberOfLines: 1 }}>
                [{source().id ?? index() + 1}] {source().title}
              </Text>
              <Text
                class="text-[11px] text-muted-foreground"
                style={{ numberOfLines: 1 }}
              >
                {source().snippet || source().url}
              </Text>
            </Button>
          )}
        </Each>
      </View>
    </View>
  );
}
