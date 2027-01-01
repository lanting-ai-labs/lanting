import {
  cleanup,
  computed,
  effect,
  Image,
  keymap,
  List,
  openUrl,
  platform,
  Scroll,
  signal,
  Text,
  token,
  Video,
  View,
  WebView,
  windowSize,
} from "nsh";
import type { Accessor, InputRef, ListRef, ScrollRef, WebViewRef } from "nsh";
import { AlertDialog, Button, Input, Select, TextView } from "nsh/base";
import type { SelectItem } from "nsh/base";

import { callMcpAppTool } from "../api";
import type {
  Agent,
  Approval,
  FeedbackRating,
  Goal,
  ModelInfo,
  PermissionMode,
  ReasoningEffort,
  RunTreeNode,
  SessionParticipant,
  SessionReadCursor,
  SessionTurn,
} from "../api";
import {
  detectComposerContextMention,
  replaceComposerContextMention,
} from "../composer-context";
import type {
  ComposerContextMention,
  ComposerContextOption,
} from "../composer-context";
import { describeError, formatDetail, modelKey, truncateText } from "../format";
import type { ChatAttachment, ChatMessage, ChatSource } from "../format";
import {
  localConversationTurns,
  mergeConversationTurns,
  turnNumberForDisplayMessage,
  turnNumbersByMessage,
} from "../conversation-navigation";
import type { ConversationTurn } from "../conversation-navigation";
import { mcpAppDocument } from "../mcp-app";
import type { PluginCommand } from "../plugins";
import {
  ComposerContextChips,
  ComposerContextPicker,
} from "./ComposerContextPicker";
import type { ComposerContextController } from "./ComposerContextPicker";
import {
  modelCapabilitySummary,
  modelGroupLabel,
  modelSourceLabel,
} from "./ModelSelect";
import { UiIcon } from "./UiIcon";

export type ChatSendMode =
  | "chat"
  | "image"
  | "video"
  | "edit"
  | "search"
  | "study"
  | "code"
  | "shopping"
  | "plan"
  | "goal";

function isGroupableExecution(message: ChatMessage): boolean {
  return (
    message.role === "tool" &&
    !message.toolGroup &&
    !message.title?.startsWith("sources")
  );
}

function groupToolMessages(messages: ChatMessage[]): ChatMessage[] {
  const grouped: ChatMessage[] = [];
  let index = 0;
  while (index < messages.length) {
    const current = messages[index];
    if (!isGroupableExecution(current)) {
      grouped.push(current);
      index += 1;
      continue;
    }
    const steps: ChatMessage[] = [];
    while (
      index < messages.length &&
      isGroupableExecution(messages[index])
    ) {
      steps.push(messages[index]);
      index += 1;
    }
    if (steps.length < 2) {
      grouped.push(steps[0]);
      continue;
    }
    const first = steps[0];
    const last = steps[steps.length - 1];
    grouped.push({
      id: `tool-group:${first.id}:${last.id}`,
      role: "tool",
      text: "",
      streaming: false,
      messageId: first.messageId,
      runId: first.runId,
      title: "tool.group",
      toolGroup: steps,
      collapsed: true,
    });
  }
  return grouped;
}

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
  models: Accessor<ModelInfo[]>;
  selectedModel: Accessor<string | null>;
  fallbackModel?: Accessor<string | null>;
  reasoningEffort: Accessor<ReasoningEffort | null>;
  permissionMode: Accessor<PermissionMode>;
  pluginCommands?: Accessor<PluginCommand[]>;
  pendingAttachments: Accessor<ChatAttachment[]>;
  queuedMessages: Accessor<QueuedChatMessage[]>;
  feedback: Accessor<Record<string, FeedbackRating>>;
  prediction?: Accessor<string | null>;
  narrow: Accessor<boolean>;
  groupChat?: Accessor<boolean>;
  participants?: Accessor<SessionParticipant[]>;
  readCursors?: Accessor<SessionReadCursor[]>;
  composerContext?: ComposerContextController;
  agent?: Accessor<Agent | null>;
  branchCount?: number;
  branchIndex?: number;
  onBranchPrev?: () => void;
  onBranchNext?: () => void;
  onLoadMoreMessages?: () => void;
  turns?: Accessor<SessionTurn[]>;
  turnTotal?: Accessor<number>;
  turnsHasMore?: Accessor<boolean>;
  loadingTurns?: Accessor<boolean>;
  navigationKey?: Accessor<string>;
  onLoadMoreTurns?: () => Promise<boolean>;
  onLoadMessagesThrough?: (messageId: string) => Promise<boolean>;
  onLoadSessionStart?: () => Promise<boolean>;
  onDraftChange: (value: string) => void;
  onSelectModel: (value: string | null) => void;
  onSelectReasoning: (value: ReasoningEffort | null) => void;
  onSelectPermission: (value: PermissionMode) => void;
  onUsePluginCommand?: (command: PluginCommand) => void;
  onAcceptPrediction?: () => void;
  onSend: () => void;
  onSendSearch?: () => void;
  onSendStudy?: () => void;
  onSendCode?: () => void;
  onSendShopping?: () => void;
  onSendPlan?: () => void;
  onSendGoal?: () => void;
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
  onOpenPlanGoal?: () => void;
  activeGoal?: Accessor<Goal | null>;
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

function cursorAfterEdit(
  previous: string,
  next: string,
  cursor: number | null,
): number {
  if (cursor === null || cursor < 0 || cursor > previous.length) return next.length;
  let prefix = 0;
  while (
    prefix < previous.length &&
    prefix < next.length &&
    previous.charAt(prefix) === next.charAt(prefix)
  ) {
    prefix += 1;
  }
  let suffix = 0;
  while (
    suffix < previous.length - prefix &&
    suffix < next.length - prefix &&
    previous.charAt(previous.length - 1 - suffix) ===
      next.charAt(next.length - 1 - suffix)
  ) {
    suffix += 1;
  }
  return Math.max(prefix, next.length - suffix);
}

export function ChatPanel(props: ChatPanelProps) {
  const selectionStart = signal<number | null>(null);
  const selectionEnd = signal<number | null>(null);
  const dismissedContextKey = signal<string | null>(null);
  const toolsOpen = signal(false);
  const modelConfigOpen = signal(false);
  const displayMessages = computed(() => groupToolMessages(props.messages()));
  const currentTurnNumber = signal<number | null>(null);
  const turnMenuOpen = signal(false);
  const topNavigationVisible = signal(false);
  const bottomNavigationVisible = signal(false);
  const turnNavigationBusy = signal<"start" | "turn" | "end" | null>(null);
  const turnNavigationError = signal<string | null>(null);
  const highlightedMessageId = signal<string | null>(null);
  const failedTurnTarget = signal<ConversationTurn | null>(null);
  const failedSessionStart = signal(false);
  let highlightTimer: number | null = null;
  let composerInputRef: InputRef | null = null;
  let messageListRef: ListRef | null = null;
  let activeNavigationKey = props.navigationKey?.() ?? "";

  const localTurns = computed(() => localConversationTurns(props.messages()));
  const conversationTurns = computed(() =>
    mergeConversationTurns(
      props.turns?.() ?? [],
      localTurns(),
      props.turnTotal?.() ?? localTurns().length,
    ),
  );
  const conversationTurnTotal = computed(() =>
    Math.max(
      props.turnTotal?.() ?? 0,
      conversationTurns().length,
    ),
  );
  const turnByMessage = computed(() =>
    turnNumbersByMessage(props.messages(), conversationTurns()),
  );
  const activeTurnNumber = (): number | null =>
    currentTurnNumber() ??
    conversationTurns()[conversationTurns().length - 1]?.number ??
    null;
  const currentTurn = (): ConversationTurn | null =>
    conversationTurns().find((turn) => turn.number === activeTurnNumber()) ??
    conversationTurns()[conversationTurns().length - 1] ??
    null;
  const messageViewabilityConfig = {
    itemVisiblePercentThreshold: 1,
    minimumViewTime: 50,
  };

  const flashMessage = (messageId: string): void => {
    if (highlightTimer !== null) clearTimeout(highlightTimer);
    highlightedMessageId.set(messageId);
    highlightTimer = setTimeout(() => {
      highlightedMessageId.set(null);
      highlightTimer = null;
    }, 1400);
  };

  cleanup(() => {
    if (highlightTimer !== null) clearTimeout(highlightTimer);
  });

  const syncNavigationKey = (): void => {
    const next = props.navigationKey?.() ?? "";
    if (next === activeNavigationKey) return;
    activeNavigationKey = next;
    currentTurnNumber.set(null);
    turnMenuOpen.set(false);
    topNavigationVisible.set(false);
    bottomNavigationVisible.set(false);
    turnNavigationBusy.set(null);
    turnNavigationError.set(null);
    highlightedMessageId.set(null);
    failedTurnTarget.set(null);
    failedSessionStart.set(false);
  };

  const handleViewableMessages = (info: {
    viewableItems: Array<{ index: number | null; isViewable: boolean }>;
  }): void => {
    syncNavigationKey();
    const first = info.viewableItems
      .filter(
        (item): item is { index: number; isViewable: true } =>
          item.isViewable && item.index !== null,
      )
      .sort((left, right) => left.index - right.index)[0];
    if (!first) return;
    const message = displayMessages()[first.index];
    if (!message) return;
    const number = turnNumberForDisplayMessage(message, turnByMessage());
    if (number !== null) currentTurnNumber.set(number);
  };

  const displayIndexForMessage = (messageId: string): number =>
    displayMessages().findIndex(
      (message) =>
        message.messageId === messageId ||
        message.id === messageId ||
        message.toolGroup?.some((step) => step.messageId === messageId) === true,
    );

  const navigateToTurn = async (turn: ConversationTurn): Promise<void> => {
    syncNavigationKey();
    if (turnNavigationBusy()) return;
    turnNavigationBusy.set("turn");
    turnNavigationError.set(null);
    failedTurnTarget.set(null);
    failedSessionStart.set(false);
    try {
      let index = displayIndexForMessage(turn.messageId);
      if (index < 0) {
        const loaded =
          (await props.onLoadMessagesThrough?.(turn.messageId)) ?? false;
        if (!loaded) {
          failedTurnTarget.set(turn);
          turnNavigationError.set("未能加载目标轮次");
          return;
        }
        await new Promise<void>((resolve) => setTimeout(resolve, 0));
        index = displayIndexForMessage(turn.messageId);
      }
      if (index < 0 || !messageListRef) {
        failedTurnTarget.set(turn);
        turnNavigationError.set("未能定位目标轮次");
        return;
      }
      messageListRef.scrollToIndex({
        index,
        animated: true,
        viewOffset: 12,
      });
      currentTurnNumber.set(turn.number);
      turnMenuOpen.set(false);
      flashMessage(turn.messageId);
    } catch {
      failedTurnTarget.set(turn);
      turnNavigationError.set("未能定位目标轮次");
    } finally {
      turnNavigationBusy.set(null);
    }
  };

  const navigateToSessionStart = async (): Promise<void> => {
    syncNavigationKey();
    if (turnNavigationBusy()) return;
    turnNavigationBusy.set("start");
    turnNavigationError.set(null);
    failedTurnTarget.set(null);
    failedSessionStart.set(false);
    try {
      const loaded = (await props.onLoadSessionStart?.()) ?? true;
      if (!loaded) {
        failedSessionStart.set(true);
        turnNavigationError.set("未能加载会话起始");
        return;
      }
      await new Promise<void>((resolve) => setTimeout(resolve, 0));
      if (!messageListRef || displayMessages().length === 0) {
        failedSessionStart.set(true);
        turnNavigationError.set("未能定位会话起始");
        return;
      }
      messageListRef.scrollToIndex({ index: 0, animated: true, viewOffset: 12 });
      const firstMessage = displayMessages()[0];
      const firstTurn = conversationTurns()[0]?.number ?? null;
      currentTurnNumber.set(firstTurn);
      flashMessage(firstMessage.messageId ?? firstMessage.id);
    } catch {
      failedSessionStart.set(true);
      turnNavigationError.set("未能加载会话起始");
    } finally {
      turnNavigationBusy.set(null);
    }
  };

  const navigateToSessionEnd = (): void => {
    syncNavigationKey();
    if (turnNavigationBusy()) return;
    turnNavigationBusy.set("end");
    turnNavigationError.set(null);
    failedTurnTarget.set(null);
    failedSessionStart.set(false);
    try {
      const messages = displayMessages();
      const index = messages.length - 1;
      const lastMessage = messages[index];
      if (index < 0 || !lastMessage || !messageListRef) {
        turnNavigationError.set("未能定位会话结束");
        return;
      }
      messageListRef.scrollToIndex({
        index,
        animated: true,
        viewOffset: 12,
      });
      currentTurnNumber.set(
        conversationTurns()[conversationTurns().length - 1]?.number ?? null,
      );
      turnMenuOpen.set(false);
      flashMessage(lastMessage.messageId ?? lastMessage.id);
    } finally {
      turnNavigationBusy.set(null);
    }
  };

  const moveTurn = (offset: -1 | 1): void => {
    const turns = conversationTurns();
    const current = currentTurn();
    if (!current) return;
    const index = turns.findIndex((turn) => turn.number === current.number);
    const target = turns[index + offset];
    if (target) void navigateToTurn(target);
  };

  const retryTurnNavigation = (): void => {
    if (failedSessionStart()) {
      void navigateToSessionStart();
      return;
    }
    const target = failedTurnTarget();
    if (target) void navigateToTurn(target);
  };

  const readReceipt = (): string | null =>
    props.groupChat?.()
      ? groupReadReceipt(
          props.messages(),
          props.participants?.() ?? [],
          props.readCursors?.() ?? [],
        )
      : null;

  const contextMention = (): ComposerContextMention | null => {
    if (!props.composerContext) return null;
    const start = selectionStart();
    const end = selectionEnd();
    if (start !== null && end !== null && start !== end) return null;
    const text = props.draft();
    const cursor =
      start !== null && start >= 0 && start <= text.length
        ? start
        : text.length;
    const mention = detectComposerContextMention(text, cursor, {
      groupChat: props.groupChat?.() ?? false,
    });
    if (!mention) return null;
    const key = `${mention.start}:${mention.end}:${mention.query}`;
    return dismissedContextKey() === key ? null : mention;
  };

  const dismissContextMenu = (): void => {
    const mention = contextMention();
    if (!mention) return;
    dismissedContextKey.set(
      `${mention.start}:${mention.end}:${mention.query}`,
    );
  };

  const ensureContextDataFor = (text: string, cursor: number): void => {
    const controller = props.composerContext;
    if (!controller) return;
    const mention = detectComposerContextMention(text, cursor, {
      groupChat: props.groupChat?.() ?? false,
    });
    if (!mention) return;
    controller.ensureFiles();
    controller.ensureCollections();
  };

  const updateComposerValue = (value: string): void => {
    const nextCursor = cursorAfterEdit(
      props.draft(),
      value,
      selectionStart(),
    );
    selectionStart.set(nextCursor);
    selectionEnd.set(nextCursor);
    dismissedContextKey.set(null);
    props.onDraftChange(value);
    ensureContextDataFor(value, nextCursor);
  };

  const updateComposerSelection = (start: number, end: number): void => {
    const previousStart = selectionStart();
    const previousEnd = selectionEnd();
    selectionStart.set(start);
    selectionEnd.set(end);
    if (start !== end || previousStart !== start || previousEnd !== end) {
      dismissedContextKey.set(null);
    }
    if (start === end) ensureContextDataFor(props.draft(), start);
  };

  const selectContextOption = (option: ComposerContextOption): void => {
    const controller = props.composerContext;
    const mention = contextMention();
    if (!controller || !mention) return;
    const replaced = replaceComposerContextMention(props.draft(), mention);
    selectionStart.set(replaced.cursor);
    selectionEnd.set(replaced.cursor);
    dismissedContextKey.set(null);
    props.onDraftChange(replaced.text);

    if (option.kind === "agent") {
      controller.onSelectAgent(option.id);
    } else if (option.kind === "file") {
      const file = controller.files().find((item) => item.id === option.id);
      if (file) controller.onAttachFile(file);
    } else if (option.kind === "knowledge") {
      controller.onToggleKnowledgeCollection(option.id);
    } else if (option.serverId && option.connectionId) {
      controller.onSelectMcpAccount(option.serverId, option.connectionId);
    }

    composerInputRef?.focus();
    composerInputRef?.setSelection(replaced.cursor, replaced.cursor);
  };

  const runComposerTool = (action: () => void): void => {
    toolsOpen.set(false);
    modelConfigOpen.set(false);
    action();
  };

  const submitComposer = (): void => {
    toolsOpen.set(false);
    modelConfigOpen.set(false);
    props.onSend();
  };

  const hasComposerContext = (): boolean =>
    props.pendingAttachments().length > 0 ||
    Boolean(props.composerContext?.selectedAgentId()) ||
    (props.composerContext?.selectedKnowledgeCollectionIds().length ?? 0) > 0 ||
    Object.keys(props.composerContext?.selectedMcpAccounts() ?? {}).length > 0;

  const showVoiceButton = (): boolean =>
    !props.running() &&
    props.draft().trim().length === 0 &&
    !hasComposerContext() &&
    Boolean(props.onToggleVoice);

  const toolButtonClass =
    "h-9 w-full flex-row items-center gap-2 rounded-xl px-2.5 text-left active:bg-accent disabled:opacity-40";

  const effectiveModel = (): string | null =>
    props.selectedModel() ?? props.fallbackModel?.() ?? null;
  const modelGroups = (): Array<{ label: string; models: ModelInfo[] }> => {
    const groups = new Map<string, ModelInfo[]>();
    for (const model of props.models()) {
      const label = modelGroupLabel(model);
      const current = groups.get(label) ?? [];
      current.push(model);
      groups.set(label, current);
    }
    return Array.from(groups.entries()).map(([label, models]) => ({
      label,
      models,
    }));
  };
  const selectedModelTitle = (): string => {
    const key = effectiveModel();
    if (!key) return "选择模型";
    const found = props.models().find((model) => modelKey(model) === key);
    return found ? found.display_name : key;
  };
  const reasoningSupported = (): boolean => {
    const key = effectiveModel();
    if (!key) return false;
    const found = props.models().find((model) => modelKey(model) === key);
    return Boolean(found?.capabilities.reasoning);
  };
  const reasoningItems = (): SelectItem[] => [
    { value: "", title: "默认思考" },
    { value: "minimal", title: "极低" },
    { value: "low", title: "低" },
    { value: "medium", title: "中" },
    { value: "high", title: "高" },
  ];
  const reasoningTitle = (): string => {
    const effort = props.reasoningEffort();
    if (!effort) return "默认";
    return reasoningItems().find((item) => item.value === effort)?.title ?? effort;
  };
  const permissionItems: SelectItem[] = [
    { value: "request", title: "请求批准" },
    { value: "approve_for_me", title: "帮我批准" },
    { value: "full_access", title: "完全访问" },
  ];
  const permissionTitle = (): string =>
    permissionItems.find((item) => item.value === props.permissionMode())?.title ??
    "请求批准";
  const pluginCommands = (): PluginCommand[] => props.pluginCommands?.() ?? [];
  const popupClass =
    "rounded-xl border border-border bg-popover p-1.5 shadow-lg";
  const itemClass =
    "rounded-lg px-2.5 py-2 text-sm text-popover-foreground focus:bg-accent selected:font-medium";

  return (
    <View class="relative flex-1 bg-background" style={{ paddingBottom: "env(keyboard-inset-height)" }}>
      <View class="h-14 flex-row items-center gap-2 border-b border-border/60 px-4">
        <View class="min-w-0 flex-1 flex-row items-center gap-2">
          <Text
            testID="chat-title"
            class="text-[15px] font-semibold text-foreground"
            style={{ numberOfLines: 1 }}
          >
            {props.title() ?? "新会话"}
          </Text>
          <If when={props.groupChat?.() ?? false}>
            <Text
              testID="group-chat-badge"
              class="rounded-full bg-secondary px-2 py-0.5 text-[11px] text-muted-foreground"
            >
              群聊 · {props.participants?.().length ?? 0} 人
            </Text>
            <If when={readReceipt() !== null}>
              <Text
                testID="group-chat-read-count"
                class="rounded-full bg-secondary px-2 py-0.5 text-[11px] text-muted-foreground"
              >
                {readReceipt()}
              </Text>
            </If>
          </If>
        </View>
        <View class="flex-row items-center gap-0.5">
          <If when={Boolean(props.onOpenPlanGoal)}>
            <Button
              testID="open-plan-goal"
              accessibilityLabel="计划与目标"
              onPress={() => props.onOpenPlanGoal?.()}
              class="h-9 flex-row items-center gap-1.5 rounded-[8px] px-2 active:bg-accent"
            >
              <UiIcon name="activity" size={17} color={token("foreground")} />
              <If when={Boolean(props.activeGoal?.())}>
                <Text class="max-w-24 text-[11px] text-muted-foreground" style={{ numberOfLines: 1 }}>
                  {goalStatusLabel(props.activeGoal?.()?.status)}
                </Text>
              </If>
            </Button>
          </If>
          <If when={Boolean(props.onOpenPrompts)}>
            <Button
              testID="prompt-library"
              accessibilityLabel="提示词"
              onPress={() => props.onOpenPrompts?.()}
              class="h-9 w-9 items-center justify-center rounded-[8px] active:bg-accent"
            >
              <UiIcon name="message-square" size={18} color={token("foreground")} />
            </Button>
          </If>
          <If when={Boolean(props.onOpenCanvas && props.title())}>
            <Button
              testID="open-canvas"
              accessibilityLabel="画布"
              onPress={() => props.onOpenCanvas?.()}
              class="h-9 w-9 items-center justify-center rounded-[8px] active:bg-accent"
            >
              <UiIcon name="panel-top" size={18} color={token("foreground")} />
            </Button>
          </If>
          <If when={Boolean(props.onShare && props.title())}>
            <Button
              testID="share-session"
              accessibilityLabel="分享"
              onPress={() => props.onShare?.()}
              class="h-9 w-9 items-center justify-center rounded-[8px] active:bg-accent"
            >
              <UiIcon name="share" size={17} color={token("foreground")} />
            </Button>
          </If>
          <If when={Boolean(props.onExport && props.title())}>
            <Button
              testID="export-session"
              accessibilityLabel="导出"
              onPress={() => props.onExport?.()}
              class="h-9 w-9 items-center justify-center rounded-[8px] active:bg-accent"
            >
              <UiIcon name="download" size={17} color={token("foreground")} />
            </Button>
          </If>
        </View>
      </View>

      <If when={(props.branchCount ?? 0) > 1}>
        <View class="flex-row items-center justify-center gap-2 py-1">
          <Button
            testID="branch-prev"
            accessibilityLabel="上一条分支"
            onPress={() => props.onBranchPrev?.()}
            class="h-8 w-8 items-center justify-center rounded-full active:bg-accent"
          >
            <Text class="text-base text-foreground">‹</Text>
          </Button>
          <Text testID="branch-indicator" class="text-xs text-muted-foreground">
            分支 {(props.branchIndex ?? 0) + 1}/{props.branchCount ?? 0}
          </Text>
          <Button
            testID="branch-next"
            accessibilityLabel="下一条分支"
            onPress={() => props.onBranchNext?.()}
            class="h-8 w-8 items-center justify-center rounded-full active:bg-accent"
          >
            <Text class="text-base text-foreground">›</Text>
          </Button>
        </View>
      </If>

      <If when={props.hasMoreMessages?.() ?? false}>
        <View class="items-center py-2">
          <Button
            testID="load-older-messages"
            disabled={props.loadingMoreMessages?.() ?? false}
            onPress={() => props.onLoadMoreMessages?.()}
            class="rounded-full px-3 py-1.5 active:bg-accent disabled:opacity-40"
          >
            <Text class="text-xs text-muted-foreground">
              {(props.loadingMoreMessages?.() ?? false) ? "加载中…" : "加载更早消息"}
            </Text>
          </Button>
        </View>
      </If>

      <If when={Boolean(props.activeGoal?.())}>
        <View class="w-full max-w-[820px] self-center px-4 pb-2">
          <Button
            testID="active-goal-banner"
            onPress={() => props.onOpenPlanGoal?.()}
            class="w-full flex-row items-center gap-3 rounded-[8px] border border-border bg-card px-3 py-2.5 text-left active:bg-accent"
          >
            <UiIcon name="activity" size={17} color={token("primary")} />
            <View class="min-w-0 flex-1 gap-0.5">
              <Text class="text-xs font-semibold text-foreground" style={{ numberOfLines: 1 }}>
                {props.activeGoal?.()?.title}
              </Text>
              <Text class="text-[11px] text-muted-foreground" style={{ numberOfLines: 1 }}>
                {goalBannerDetail(props.activeGoal?.() ?? null)}
              </Text>
            </View>
            <Text class="text-[11px] font-medium text-primary">
              {goalStatusLabel(props.activeGoal?.()?.status)}
            </Text>
          </Button>
        </View>
      </If>

      <View class="relative flex-1">
        <List
          testID="messages"
          ref={(node) => {
            messageListRef = node;
          }}
          each={displayMessages()}
          keyExtractor={(message) => message.id}
          estimatedItemSize={88}
          viewabilityConfig={messageViewabilityConfig}
          onViewableItemsChange={handleViewableMessages}
          style={{ flex: 1 }}
          contentStyle={{
            paddingHorizontal: props.narrow() ? 16 : 32,
            paddingVertical: 24,
            gap: 24,
          }}
          maintainVisibleContentPosition={{ autoscrollToBottomThreshold: 100 }}
          keyboardDismissMode={keyboardDismissMode}
          empty={
            <View
              class="items-center justify-center gap-4 px-5 py-12"
              style={{ minHeight: 420 }}
            >
              <Text class="text-center text-[28px] font-medium text-foreground">
                {props.agent?.()?.name
                  ? `与 ${props.agent?.()?.name} 开始对话`
                  : "今天有什么可以帮你？"}
              </Text>
              <If when={props.agent?.()?.description}>
                <Text class="max-w-[560px] text-center text-sm text-muted-foreground">
                  {props.agent?.()?.description}
                </Text>
              </If>
              <If when={(props.agent?.()?.conversation_starters?.length ?? 0) > 0}>
                <View class="mt-2 flex-row flex-wrap justify-center gap-2">
                  <Each
                    of={props.agent?.()?.conversation_starters ?? []}
                    key={(starter) => starter}
                  >
                    {(starter) => (
                      <Button
                        onPress={() => {
                          props.onDraftChange(starter());
                          props.onSend();
                        }}
                        class="rounded-full border border-border bg-background px-4 py-2 shadow-sm active:bg-accent"
                      >
                        <Text class="text-[13px] text-foreground">{starter()}</Text>
                      </Button>
                    )}
                  </Each>
                </View>
              </If>
            </View>
          }
        >
          {(message) => (
            <MessageRow
              message={message}
              highlighted={
                message().messageId === highlightedMessageId() ||
                message().id === highlightedMessageId()
              }
              messages={props.messages}
              running={props.running}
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

      <If when={props.messages().length > 0}>
        <View
          testID="top-navigation-zone"
          class={
            topNavigationVisible()
              ? "absolute left-0 right-0 top-0 z-40 h-16"
              : "absolute left-0 right-0 top-0 z-40 h-2"
          }
          onMouseEnter={() => {
            syncNavigationKey();
            topNavigationVisible.set(true);
          }}
          onMouseLeave={() => {
            topNavigationVisible.set(false);
            turnMenuOpen.set(false);
          }}
        >
          <If when={topNavigationVisible()}>
            <View class="absolute left-0 right-0 top-2 items-center">
              <View class="h-9 flex-row items-center gap-0.5 rounded-full border border-border bg-popover/95 px-1 shadow-lg">
                <If when={conversationTurnTotal() > 0}>
                  <Button
                    testID="previous-turn"
                    accessibilityLabel="上一轮"
                    disabled={
                      turnNavigationBusy() !== null ||
                      !conversationTurns().some(
                        (turn) =>
                          turn.number === (activeTurnNumber() ?? 0) - 1,
                      )
                    }
                    onPress={() => moveTurn(-1)}
                    class="h-7 w-7 items-center justify-center rounded-full active:bg-accent disabled:opacity-30"
                  >
                    <UiIcon
                      name="chevron-up"
                      size={15}
                      color={token("foreground")}
                    />
                  </Button>
                  <Button
                    testID="turn-navigator"
                    accessibilityLabel={`第 ${activeTurnNumber() ?? 0} 轮，共 ${conversationTurnTotal()} 轮`}
                    accessibilityState={{ expanded: turnMenuOpen() }}
                    disabled={turnNavigationBusy() !== null}
                    onPress={() => {
                      syncNavigationKey();
                      turnMenuOpen.update((open) => !open);
                    }}
                    class={
                      turnMenuOpen()
                        ? "h-7 flex-row items-center gap-1 rounded-full bg-accent px-2.5 active:bg-accent"
                        : "h-7 flex-row items-center gap-1 rounded-full px-2.5 active:bg-accent"
                    }
                  >
                    <Text class="text-[11px] font-medium text-foreground">
                      {turnNavigationBusy() === "turn"
                        ? "正在定位…"
                        : `第 ${activeTurnNumber() ?? 0} / ${conversationTurnTotal()} 轮`}
                    </Text>
                    <UiIcon
                      name="chevron-down"
                      size={13}
                      color={token("muted-foreground")}
                    />
                  </Button>
                  <Button
                    testID="next-turn"
                    accessibilityLabel="下一轮"
                    disabled={
                      turnNavigationBusy() !== null ||
                      !conversationTurns().some(
                        (turn) =>
                          turn.number === (activeTurnNumber() ?? 0) + 1,
                      )
                    }
                    onPress={() => moveTurn(1)}
                    class="h-7 w-7 items-center justify-center rounded-full active:bg-accent disabled:opacity-30"
                  >
                    <UiIcon
                      name="chevron-down"
                      size={15}
                      color={token("foreground")}
                    />
                  </Button>
                </If>
              </View>
            </View>

            <Button
              testID="jump-session-end"
              accessibilityLabel="回到会话结束"
              disabled={turnNavigationBusy() !== null}
              onPress={navigateToSessionEnd}
              class="absolute right-3 top-2 h-9 flex-row items-center gap-1.5 rounded-full border border-border bg-popover/95 px-3 shadow-lg active:bg-accent disabled:opacity-40"
            >
              <If when={!props.narrow()}>
                <Text class="text-[11px] font-medium text-foreground">
                  {turnNavigationBusy() === "end"
                    ? "正在定位…"
                    : "会话结束"}
                </Text>
              </If>
              <UiIcon
                name="arrow-down-to-line"
                size={15}
                color={token("muted-foreground")}
              />
            </Button>

            <If when={turnMenuOpen()}>
              <View class="absolute left-0 right-0 top-[44px] z-50 items-center">
                <View
                  testID="turn-menu"
                  class="overflow-hidden rounded-2xl border border-border bg-popover shadow-lg"
                  style={{
                    width: props.narrow()
                      ? Math.max(260, windowSize().width - 24)
                      : 420,
                  }}
                >
                  <View class="flex-row items-center gap-2 border-b border-border px-3 py-2.5">
                    <View class="min-w-0 flex-1">
                      <Text class="text-xs font-medium text-foreground">
                        会话轮次
                      </Text>
                      <Text class="text-[10px] text-muted-foreground">
                        共 {conversationTurnTotal()} 轮
                      </Text>
                    </View>
                    <Button
                      testID="close-turn-menu"
                      accessibilityLabel="关闭轮次列表"
                      onPress={() => turnMenuOpen.set(false)}
                      class="h-7 w-7 items-center justify-center rounded-[8px] active:bg-accent"
                    >
                      <UiIcon
                        name="x"
                        size={14}
                        color={token("muted-foreground")}
                      />
                    </Button>
                  </View>
                  <Scroll style={{ maxHeight: 304 }}>
                    <View class="gap-0.5 p-1.5">
                      <Each
                        of={conversationTurns().slice().reverse()}
                        key={(turn) => `${turn.number}:${turn.messageId}`}
                      >
                        {(turn) => (
                          <Button
                            testID={`turn-option-${turn().number}`}
                            accessibilityState={{
                              selected:
                                turn().number === activeTurnNumber(),
                            }}
                            onPress={() => {
                              void navigateToTurn(turn());
                            }}
                            class={
                              turn().number === activeTurnNumber()
                                ? "w-full flex-row items-center gap-3 rounded-[8px] bg-accent px-2.5 py-2 text-left active:bg-accent"
                                : "w-full flex-row items-center gap-3 rounded-[8px] px-2.5 py-2 text-left active:bg-muted"
                            }
                          >
                            <Text
                              class={
                                turn().number === activeTurnNumber()
                                  ? "w-7 text-center text-[11px] font-semibold text-primary"
                                  : "w-7 text-center text-[11px] font-medium text-muted-foreground"
                              }
                            >
                              {turn().number}
                            </Text>
                            <Text
                              class="min-w-0 flex-1 text-xs text-foreground"
                              style={{ numberOfLines: 1 }}
                            >
                              {turn().preview}
                            </Text>
                          </Button>
                        )}
                      </Each>
                      <If when={props.turnsHasMore?.() ?? false}>
                        <Button
                          testID="load-older-turns"
                          disabled={props.loadingTurns?.() ?? false}
                          onPress={() => {
                            void props.onLoadMoreTurns?.();
                          }}
                          class="mt-1 rounded-[8px] px-3 py-2 active:bg-muted disabled:opacity-40"
                        >
                          <Text class="text-center text-[11px] text-muted-foreground">
                            {(props.loadingTurns?.() ?? false)
                              ? "正在加载…"
                              : "加载更早轮次"}
                          </Text>
                        </Button>
                      </If>
                    </View>
                  </Scroll>
                </View>
              </View>
            </If>

            <If when={Boolean(turnNavigationError())}>
              <View class="absolute left-0 right-0 top-[46px] items-center">
                <View class="flex-row items-center gap-2 rounded-full border border-border bg-popover px-3 py-1.5 shadow-sm">
                  <Text
                    testID="turn-navigation-error"
                    class="text-[11px] text-destructive"
                  >
                    {turnNavigationError()}
                  </Text>
                  <Button
                    testID="retry-turn-navigation"
                    onPress={retryTurnNavigation}
                    class="rounded-[6px] px-2 py-0.5 active:bg-accent"
                  >
                    <Text class="text-[11px] font-medium text-primary">重试</Text>
                  </Button>
                </View>
              </View>
            </If>
          </If>
        </View>

        <View
          testID="bottom-navigation-zone"
          class={
            bottomNavigationVisible()
              ? "absolute bottom-0 left-0 right-0 z-40 h-14"
              : "absolute bottom-0 left-0 right-0 z-40 h-2"
          }
          onMouseEnter={() => {
            syncNavigationKey();
            bottomNavigationVisible.set(true);
          }}
          onMouseLeave={() => bottomNavigationVisible.set(false)}
        >
          <If when={bottomNavigationVisible()}>
            <View class="absolute bottom-2 left-0 right-0 items-center">
              <Button
                testID="jump-session-start"
                accessibilityLabel="回到会话起始"
                disabled={turnNavigationBusy() !== null}
                onPress={() => {
                  void navigateToSessionStart();
                }}
                class="h-9 flex-row items-center gap-1.5 rounded-full border border-border bg-popover/95 px-3 shadow-lg active:bg-accent disabled:opacity-40"
              >
                <UiIcon
                  name="arrow-up-to-line"
                  size={15}
                  color={token("muted-foreground")}
                />
                <Text class="text-[11px] font-medium text-foreground">
                  {turnNavigationBusy() === "start"
                    ? "正在回到起始…"
                    : "会话起始"}
                </Text>
              </Button>
            </View>
            <If when={Boolean(turnNavigationError())}>
              <View class="absolute bottom-[46px] left-0 right-0 items-center">
                <View class="flex-row items-center gap-2 rounded-full border border-border bg-popover px-3 py-1.5 shadow-sm">
                  <Text class="text-[11px] text-destructive">
                    {turnNavigationError()}
                  </Text>
                  <Button
                    onPress={retryTurnNavigation}
                    class="rounded-[6px] px-2 py-0.5 active:bg-accent"
                  >
                    <Text class="text-[11px] font-medium text-primary">重试</Text>
                  </Button>
                </View>
              </View>
            </If>
          </If>
        </View>
      </If>
      </View>

      <If when={props.runTree().length > 1}>
        <View class="w-full max-w-[820px] self-center px-4 pb-2">
          <View class="gap-1 rounded-2xl border border-border bg-background p-3">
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
        </View>
      </If>

      <If when={props.approvals().some((approval) => approval.status === "pending")}>
        <View class="w-full max-w-[820px] self-center gap-2 px-4 pb-2">
          <Each
            of={props.approvals().filter((approval) => approval.status === "pending")}
            key={(approval) => approval.id}
          >
            {(approval) => (
              <View
                testID={`approval-card-${approval().id}`}
                class="gap-2 rounded-2xl border border-border bg-background p-3 shadow-sm"
              >
                <Text class="text-sm font-medium text-foreground">
                  需要审批：{approval().tool_name}
                </Text>
                <Text class="text-xs text-muted-foreground">
                  {truncateText(JSON.stringify(approval().args ?? {}), 240)}
                </Text>
                <View class="flex-row items-center gap-2">
                  <Button
                    testID={`approval-approve-${approval().id}`}
                    onPress={() => props.onDecideApproval(approval().id, "approved")}
                    class="rounded-full bg-primary px-3 py-1.5 active:bg-primary/90"
                  >
                    <Text class="text-xs text-primary-foreground">批准</Text>
                  </Button>
                  <Button
                    testID={`approval-deny-${approval().id}`}
                    onPress={() => props.onDecideApproval(approval().id, "denied")}
                    class="rounded-full px-3 py-1.5 active:bg-destructive/10"
                  >
                    <Text class="text-xs text-destructive">拒绝</Text>
                  </Button>
                </View>
              </View>
            )}
          </Each>
        </View>
      </If>

      <If when={props.queuedMessages().length > 0}>
        <View class="w-full max-w-[820px] self-center px-3 pb-2">
          <View
            testID="message-queue"
            class="gap-2 rounded-2xl border border-border bg-background p-3 shadow-sm"
          >
            <View class="flex-row items-center justify-between gap-2">
              <Text class="text-xs font-medium text-foreground">
                待发送 · {props.queuedMessages().length}
              </Text>
              <If when={!props.running()}>
                <Button
                  testID="resume-queue"
                  onPress={props.onResumeQueue}
                  class="rounded-full bg-primary px-3 py-1 active:bg-primary/90"
                >
                  <Text class="text-[11px] text-primary-foreground">继续发送</Text>
                </Button>
              </If>
            </View>
            <Each of={props.queuedMessages()} key={(item) => item.id}>
              {(item) => (
                <View
                  testID={`queued-message-${item().id}`}
                  class="flex-row items-center gap-2 rounded-xl bg-secondary px-2.5 py-2"
                >
                  <Text
                    class="flex-1 text-xs text-foreground"
                    style={{ numberOfLines: 1 }}
                  >
                    {queuePreview(item())}
                  </Text>
                  <Button
                    testID={`remove-queued-${item().id}`}
                    accessibilityLabel="移除排队消息"
                    onPress={() => props.onRemoveQueued(item().id)}
                    class="h-7 w-7 items-center justify-center rounded-full active:bg-background/70"
                  >
                    <UiIcon name="x" size={14} color={token("muted-foreground")} />
                  </Button>
                </View>
              )}
            </Each>
          </View>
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
        <View class="w-full max-w-[820px] self-center items-end px-4 pb-2">
          <Button
            testID="accept-prediction"
            onPress={() => props.onAcceptPrediction?.()}
            class="max-w-[560px] flex-row items-center gap-3 rounded-full border border-border bg-background px-4 py-2 shadow-sm active:bg-accent"
          >
            <Text
              testID="composer-prediction"
              class="flex-1 text-[13px] text-foreground"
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
        <View class="w-full max-w-[820px] self-center items-center px-4 pb-2">
          <Text
            testID="composer-dictation-status"
            class={
              props.dictationError?.()
                ? "rounded-full bg-destructive/10 px-3 py-1 text-xs text-destructive"
                : "rounded-full bg-secondary px-3 py-1 text-xs text-muted-foreground"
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

      <If when={Boolean(props.composerContext)}>
        <View class="w-full max-w-[820px] self-center px-3">
          <ComposerContextPicker
            controller={props.composerContext!}
            mention={contextMention}
            attachmentCount={() => props.pendingAttachments().length}
            onSelect={selectContextOption}
            onDismiss={dismissContextMenu}
            onManageMcp={
              props.onOpenMcpAccounts
                ? () => {
                    dismissContextMenu();
                    props.onOpenMcpAccounts?.();
                  }
                : undefined
            }
          />
        </View>
      </If>

      <If when={Boolean(props.composerContext)}>
        <View class="w-full max-w-[820px] self-center px-4">
          <ComposerContextChips
            controller={props.composerContext!}
            attachments={props.pendingAttachments}
            onRemoveAttachment={props.onRemoveAttachment}
          />
        </View>
      </If>

      <View class="px-3 pb-4 pt-2">
        <View
          class={
            toolsOpen() || modelConfigOpen()
              ? "relative z-50 w-full max-w-[820px] self-center rounded-2xl border border-input bg-card px-3 pb-1.5 pt-2 shadow-sm"
              : "relative w-full max-w-[820px] self-center rounded-2xl border border-input bg-card px-3 pb-1.5 pt-2 shadow-sm"
          }
        >
          <If when={toolsOpen() || modelConfigOpen()}>
            <View
              class="absolute z-40"
              style={{ top: -2000, bottom: -2000, left: -2000, right: -2000 }}
              onPress={() => {
                toolsOpen.set(false);
                modelConfigOpen.set(false);
              }}
            />
          </If>
          <If when={toolsOpen()}>
            <View
              testID="composer-tools"
              class="absolute bottom-[76px] left-2 z-50 w-60 gap-1 rounded-2xl border border-border bg-popover p-1.5 shadow-lg"
              accessibilityLabel="添加到对话"
            >
              <Text class="px-2 pb-1 pt-1 text-[11px] font-medium text-muted-foreground">
                添加到对话
              </Text>
              <Button
                testID="attach-file"
                onPress={() => runComposerTool(props.onPickFiles)}
                class={toolButtonClass}
              >
                <UiIcon name="paperclip" size={15} color={token("foreground")} />
                <Text class="text-xs text-foreground">文件</Text>
              </Button>
              <Button
                testID="attach-image"
                onPress={() => runComposerTool(props.onPickImages)}
                class={toolButtonClass}
              >
                <UiIcon name="image" size={15} color={token("foreground")} />
                <Text class="text-xs text-foreground">图片</Text>
              </Button>
              <If when={Boolean(props.onPickAudio)}>
                <Button
                  testID="attach-audio"
                  onPress={() => runComposerTool(() => props.onPickAudio?.())}
                  class={toolButtonClass}
                >
                  <UiIcon name="music" size={15} color={token("foreground")} />
                  <Text class="text-xs text-foreground">音频</Text>
                </Button>
              </If>
              <If when={Boolean(props.onPickVideo)}>
                <Button
                  testID="attach-video"
                  onPress={() => runComposerTool(() => props.onPickVideo?.())}
                  class={toolButtonClass}
                >
                  <UiIcon name="video" size={15} color={token("foreground")} />
                  <Text class="text-xs text-foreground">视频</Text>
                </Button>
              </If>
              <If when={Boolean(props.onSendPlan)}>
                <Button
                  testID="plan-mode"
                  onPress={() => runComposerTool(() => props.onSendPlan?.())}
                  disabled={props.draft().trim().length === 0}
                  class={toolButtonClass}
                >
                  <UiIcon name="square-pen" size={15} color={token("foreground")} />
                  <Text class="text-xs text-foreground">计划</Text>
                </Button>
              </If>
              <If when={Boolean(props.onSendGoal)}>
                <Button
                  testID="goal-mode"
                  onPress={() => runComposerTool(() => props.onSendGoal?.())}
                  disabled={props.draft().trim().length === 0}
                  class={toolButtonClass}
                >
                  <UiIcon name="activity" size={15} color={token("foreground")} />
                  <Text class="text-xs text-foreground">目标</Text>
                </Button>
              </If>
              <If when={Boolean(props.onSendSearch)}>
                <Button
                  testID="search-mode"
                  onPress={() => runComposerTool(() => props.onSendSearch?.())}
                  disabled={props.draft().trim().length === 0}
                  class={toolButtonClass}
                >
                  <UiIcon name="search" size={15} color={token("foreground")} />
                  <Text class="text-xs text-foreground">搜索</Text>
                </Button>
              </If>
              <If when={Boolean(props.onSendStudy)}>
                <Button
                  testID="study-mode"
                  onPress={() => runComposerTool(() => props.onSendStudy?.())}
                  disabled={props.draft().trim().length === 0}
                  class={toolButtonClass}
                >
                  <UiIcon name="graduation-cap" size={15} color={token("foreground")} />
                  <Text class="text-xs text-foreground">学习</Text>
                </Button>
              </If>
              <If when={Boolean(props.onSendCode)}>
                <Button
                  testID="code-mode"
                  onPress={() => runComposerTool(() => props.onSendCode?.())}
                  disabled={props.draft().trim().length === 0}
                  class={toolButtonClass}
                >
                  <UiIcon name="code" size={15} color={token("foreground")} />
                  <Text class="text-xs text-foreground">代码</Text>
                </Button>
              </If>
              <If when={Boolean(props.onSendShopping)}>
                <Button
                  testID="shopping-mode"
                  onPress={() => runComposerTool(() => props.onSendShopping?.())}
                  disabled={props.draft().trim().length === 0}
                  class={toolButtonClass}
                >
                  <UiIcon name="shopping-bag" size={15} color={token("foreground")} />
                  <Text class="text-xs text-foreground">购物</Text>
                </Button>
              </If>
              <If when={Boolean(props.onSendImage)}>
                <Button
                  testID="generate-image"
                  onPress={() => runComposerTool(() => props.onSendImage?.())}
                  disabled={props.draft().trim().length === 0}
                  class={toolButtonClass}
                >
                  <UiIcon name="wand-sparkles" size={15} color={token("foreground")} />
                  <Text class="text-xs text-foreground">生图</Text>
                </Button>
              </If>
              <If when={Boolean(props.onSendEditImage)}>
                <Button
                  testID="edit-image"
                  onPress={() => runComposerTool(() => props.onSendEditImage?.())}
                  disabled={props.draft().trim().length === 0}
                  class={toolButtonClass}
                >
                  <UiIcon name="images" size={15} color={token("foreground")} />
                  <Text class="text-xs text-foreground">改图</Text>
                </Button>
              </If>
              <If when={Boolean(props.onSendVideo)}>
                <Button
                  testID="generate-video"
                  onPress={() => runComposerTool(() => props.onSendVideo?.())}
                  disabled={props.draft().trim().length === 0}
                  class={toolButtonClass}
                >
                  <UiIcon name="clapperboard" size={15} color={token("foreground")} />
                  <Text class="text-xs text-foreground">视频</Text>
                </Button>
              </If>
              <If when={pluginCommands().length > 0}>
                <View class="my-1 h-px bg-border" />
                <Text class="px-2 py-1 text-[11px] font-medium text-muted-foreground">
                  插件命令
                </Text>
                <Each
                  of={pluginCommands()}
                  key={(command) => command.id}
                >
                  {(command) => (
                    <Button
                      testID={`composer-plugin-command-${command().id}`}
                      onPress={() =>
                        runComposerTool(() =>
                          props.onUsePluginCommand?.(command()),
                        )
                      }
                      class={toolButtonClass}
                    >
                      <UiIcon name="plug" size={15} color={token("foreground")} />
                      <View class="min-w-0 flex-1">
                        <Text class="text-xs text-foreground">
                          {command().title}
                        </Text>
                        <Text
                          class="text-[10px] text-muted-foreground"
                          style={{ numberOfLines: 1 }}
                        >
                          {command().pluginName}
                          {command().description ? ` · ${command().description}` : ""}
                        </Text>
                      </View>
                    </Button>
                  )}
                </Each>
              </If>
            </View>
          </If>

          <If when={modelConfigOpen()}>
            <View
              testID="model-config-panel"
              class={
                props.narrow()
                  ? "absolute bottom-[76px] right-1 z-50 w-[280px] gap-2 rounded-2xl border border-border bg-popover p-2.5 shadow-lg"
                  : "absolute bottom-[76px] right-2 z-50 w-[360px] gap-2 rounded-2xl border border-border bg-popover p-2.5 shadow-lg"
              }
              accessibilityLabel="模型与思考强度"
            >
              <View class="flex-row items-center justify-between gap-2">
                <View class="min-w-0 flex-1 gap-0.5">
                  <Text class="text-sm font-semibold text-foreground">
                    模型与思考强度
                  </Text>
                  <Text class="text-[11px] text-muted-foreground">
                    在同一个面板内完成模型与推理配置
                  </Text>
                </View>
                <Button
                  testID="model-config-close"
                  accessibilityLabel="关闭模型配置"
                  onPress={() => modelConfigOpen.set(false)}
                  class="h-7 w-7 items-center justify-center rounded-lg active:bg-accent"
                >
                  <UiIcon name="x" size={15} color={token("muted-foreground")} />
                </Button>
              </View>

              <Scroll style={{ maxHeight: 250 }} contentStyle={{ gap: 6 }}>
                <Each of={modelGroups()} key={(group) => group.label}>
                  {(group) => (
                    <View class="gap-1">
                      <Text class="px-1 text-[11px] font-medium text-muted-foreground">
                        {group().label}
                      </Text>
                      <Each of={group().models} key={(model) => modelKey(model)}>
                        {(model) => {
                          const selected = (): boolean =>
                            modelKey(model()) === effectiveModel();
                          return (
                            <Button
                              testID={`model-option-${model().config_id ?? model().provider}-${model().id}`}
                              onPress={() => props.onSelectModel(modelKey(model()))}
                              class={
                                selected()
                                  ? "w-full flex-row items-center gap-2 rounded-xl bg-primary/10 px-2.5 py-2 text-left active:bg-primary/15"
                                  : "w-full flex-row items-center gap-2 rounded-xl px-2.5 py-2 text-left active:bg-muted"
                              }
                            >
                              <View class="min-w-0 flex-1">
                                <Text class="text-sm text-foreground">
                                  {model().display_name}
                                </Text>
                                <Text
                                  class="text-[11px] text-muted-foreground"
                                  style={{ numberOfLines: 1 }}
                                >
                                  {model().id}
                                  {modelCapabilitySummary(model())
                                    ? ` · ${modelCapabilitySummary(model())}`
                                    : ""}
                                </Text>
                              </View>
                              <View class="rounded-full bg-secondary px-1.5 py-0.5">
                                <Text class="text-[10px] text-muted-foreground">
                                  {modelSourceLabel(model())}
                                </Text>
                              </View>
                              <If when={selected()}>
                                <Text class="text-[11px] text-primary">已选</Text>
                              </If>
                            </Button>
                          );
                        }}
                      </Each>
                    </View>
                  )}
                </Each>
              </Scroll>

              <View class="gap-1.5 border-t border-border pt-2">
                <View class="flex-row items-center justify-between gap-2">
                  <View class="flex-row items-center gap-1.5">
                    <UiIcon
                      name="brain"
                      size={14}
                      color={token("muted-foreground")}
                    />
                    <Text class="text-xs font-medium text-foreground">思考强度</Text>
                  </View>
                  <Text class="text-[11px] text-muted-foreground">
                    {reasoningSupported() ? reasoningTitle() : "当前模型不支持"}
                  </Text>
                </View>
                <If when={reasoningSupported()}>
                  <View class="flex-row flex-wrap gap-1">
                    <Each of={reasoningItems()} key={(item) => item.value || "default"}>
                      {(item) => {
                        const selected = (): boolean =>
                          (props.reasoningEffort() ?? "") === item().value;
                        return (
                          <Button
                            testID={`reasoning-option-${item().value || "default"}`}
                            onPress={() => {
                              const effort =
                                item().value === "minimal" ||
                                item().value === "low" ||
                                item().value === "medium" ||
                                item().value === "high"
                                  ? (item().value as ReasoningEffort)
                                  : null;
                              props.onSelectReasoning(effort);
                            }}
                            class={
                              selected()
                                ? "rounded-full bg-primary px-2.5 py-1 active:opacity-90"
                                : "rounded-full border border-border px-2.5 py-1 active:bg-accent"
                            }
                          >
                            <Text
                              class={
                                selected()
                                  ? "text-[11px] text-primary-foreground"
                                  : "text-[11px] text-foreground"
                              }
                            >
                              {item().title}
                            </Text>
                          </Button>
                        );
                      }}
                    </Each>
                  </View>
                </If>
              </View>
            </View>
          </If>

          <View class="relative z-50 flex-row items-end gap-1.5">
            <Button
              testID="composer-tools-toggle"
              accessibilityLabel={toolsOpen() ? "收起工具" : "添加文件等"}
              accessibilityState={{ expanded: toolsOpen() }}
              onPress={() => {
                modelConfigOpen.set(false);
                toolsOpen.update((open) => !open);
              }}
              class={
                toolsOpen()
                  ? "h-10 w-10 items-center justify-center rounded-full bg-accent active:opacity-80"
                  : "h-10 w-10 items-center justify-center rounded-full border border-border active:bg-accent"
              }
            >
              <UiIcon
                name={toolsOpen() ? "x" : "plus"}
                size={20}
                color={token("foreground")}
              />
            </Button>

            <Input
              testID="message-input"
              ref={(node) => {
                composerInputRef = node;
              }}
              value={props.draft()}
              onChange={({ value }) => updateComposerValue(value)}
              onSelectionChange={({ start, end }) =>
                updateComposerSelection(start, end)
              }
              onFocus={() =>
                ensureContextDataFor(
                  props.draft(),
                  selectionStart() ?? props.draft().length,
                )
              }
              onSubmit={() => submitComposer()}
              placeholder={
                props.running()
                  ? "输入消息并排队，@ 可调用智能体"
                  : "输入消息，@ 调用智能体、文件或知识库"
              }
              returnKeyType={returnKeyType}
              submitBehavior="submit"
              style={{
                flex: 1,
                minHeight: 40,
                paddingHorizontal: 4,
                paddingVertical: 10,
                borderWidth: 0,
                backgroundColor: "transparent",
                color: token("foreground"),
              }}
            />

            <If when={Boolean(props.onToggleDictation)}>
              <Button
                testID="composer-dictation"
                accessibilityLabel={
                  props.dictationActive?.() ? "停止听写" : "开始听写"
                }
                onPress={() => props.onToggleDictation?.()}
                disabled={
                  (props.dictationStarting?.() ?? false) ||
                  (props.dictationStopping?.() ?? false)
                }
                class={
                  props.dictationActive?.()
                    ? "h-10 w-10 items-center justify-center rounded-full bg-destructive disabled:opacity-50"
                    : "h-10 w-10 items-center justify-center rounded-full active:bg-accent disabled:opacity-40"
                }
              >
                <UiIcon
                  name={props.dictationActive?.() ? "square" : "mic"}
                  size={18}
                  color={
                    props.dictationActive?.()
                      ? token("primary-foreground")
                      : token("foreground")
                  }
                />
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
                accessibilityLabel="取消听写"
                onPress={() => props.onCancelDictation?.()}
                class="h-10 w-10 items-center justify-center rounded-full active:bg-accent"
              >
                <UiIcon name="x" size={18} color={token("foreground")} />
              </Button>
            </If>

            <If when={props.running()}>
              <View class="flex-row items-center gap-1">
                <If
                  when={
                    props.draft().trim().length > 0 ||
                    props.pendingAttachments().length > 0
                  }
                >
                  <Button
                    testID="queue-message"
                    onPress={() => submitComposer()}
                    class="h-10 rounded-full bg-secondary px-3 active:bg-accent"
                  >
                    <Text class="text-xs font-medium text-foreground">排队</Text>
                  </Button>
                </If>
                <Button
                  testID="stop-run"
                  accessibilityLabel="停止生成"
                  onPress={props.onStop}
                  class="h-10 w-10 items-center justify-center rounded-full bg-primary active:opacity-80"
                >
                  <UiIcon name="square" size={16} color={token("primary-foreground")} />
                </Button>
              </View>
            </If>
            <If
              when={showVoiceButton()}
            >
              <Button
                testID="voice-mode"
                accessibilityLabel="语音模式"
                onPress={() => props.onToggleVoice?.()}
                class="h-10 w-10 items-center justify-center rounded-full bg-primary active:opacity-80"
              >
                <UiIcon
                  name="audio-lines"
                  size={19}
                  strokeWidth={2}
                  color={token("primary-foreground")}
                />
              </Button>
            </If>
            <Button
              testID="send-message"
              accessibilityLabel="发送"
              onPress={() => submitComposer()}
              disabled={
                props.draft().trim().length === 0 &&
                props.pendingAttachments().length === 0
              }
              accessibilityState={{
                disabled:
                  props.draft().trim().length === 0 &&
                  props.pendingAttachments().length === 0,
              }}
              class={
                props.draft().trim().length === 0 &&
                props.pendingAttachments().length === 0
                  ? "h-10 flex-row items-center justify-center gap-1.5 rounded-full border border-border bg-muted px-4"
                  : "h-10 flex-row items-center justify-center gap-1.5 rounded-full bg-primary px-4 shadow-sm active:opacity-80"
              }
              style={{
                display: !props.running() && !showVoiceButton() ? "flex" : "none",
              }}
            >
              <UiIcon
                name="send"
                size={16}
                strokeWidth={2.3}
                color={
                  props.draft().trim().length === 0 &&
                  props.pendingAttachments().length === 0
                    ? token("muted-foreground")
                    : token("primary-foreground")
                }
              />
              <Text
                class={
                  props.draft().trim().length === 0 &&
                  props.pendingAttachments().length === 0
                    ? "text-sm font-medium text-muted-foreground"
                    : "text-sm font-semibold text-primary-foreground"
                }
              >
                发送
              </Text>
            </Button>
          </View>
          <View class="relative z-50 h-6 flex-row items-center justify-between gap-2 px-0.5">
            <Button
              testID="model-trigger"
              accessibilityLabel="模型与思考强度"
              accessibilityState={{ expanded: modelConfigOpen() }}
              onPress={() => {
                toolsOpen.set(false);
                modelConfigOpen.update((open) => !open);
              }}
              class="h-6 min-w-0 max-w-[55%] flex-row items-center gap-1 rounded-[6px] px-1 active:bg-accent"
            >
              <Text
                class="min-w-0 flex-1 text-[11px] font-medium text-muted-foreground"
                style={{ numberOfLines: 1 }}
              >
                {selectedModelTitle()}
              </Text>
              <If when={reasoningSupported()}>
                <View class="flex-row items-center gap-0.5 rounded-full bg-secondary px-1.5 py-0.5">
                  <UiIcon
                    name="brain"
                    size={10}
                    color={token("muted-foreground")}
                  />
                  <Text
                    class="text-[10px] text-muted-foreground"
                    style={{ numberOfLines: 1 }}
                  >
                    {reasoningTitle()}
                  </Text>
                </View>
              </If>
              <UiIcon
                name="chevron-down"
                size={11}
                color={token("muted-foreground")}
              />
            </Button>

            <Select
              testID="permission-select"
              items={permissionItems}
              value={props.permissionMode()}
              onChange={({ value }) => {
                if (
                  value === "request" ||
                  value === "approve_for_me" ||
                  value === "full_access"
                ) {
                  props.onSelectPermission(value);
                }
              }}
              accessibilityLabel="工具权限"
              popupClass={popupClass}
              backdropClass="bg-black/30"
              itemClass={itemClass}
              trigger={
                <View
                  testID="permission-trigger"
                  class="h-6 flex-row items-center gap-1 rounded-[6px] px-1 active:bg-accent"
                >
                  <UiIcon
                    name={
                      props.permissionMode() === "full_access"
                        ? "shield"
                        : "lock"
                    }
                    size={12}
                    color={
                      props.permissionMode() === "full_access"
                        ? token("primary")
                        : token("muted-foreground")
                    }
                  />
                  <Text
                    class="text-[11px] text-muted-foreground"
                    style={{ numberOfLines: 1 }}
                  >
                    {props.narrow()
                      ? props.permissionMode() === "request"
                        ? "批准"
                        : props.permissionMode() === "approve_for_me"
                          ? "代批"
                          : "完全"
                      : permissionTitle()}
                  </Text>
                  <UiIcon
                    name="chevron-down"
                    size={11}
                    color={token("muted-foreground")}
                  />
                </View>
              }
            />
          </View>
        </View>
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
                  : item.mode === "plan"
                    ? "计划"
                    : item.mode === "goal"
                      ? "目标"
                  : "对话";
  const body = item.text || item.attachments[0]?.name || "附件消息";
  const extra = item.attachments.length > 0 ? ` · ${item.attachments.length} 个附件` : "";
  return `${label} · ${truncateText(body, 90)}${extra}`;
}

function goalStatusLabel(status?: Goal["status"]): string {
  switch (status) {
    case "proposed":
      return "待确认";
    case "active":
      return "进行中";
    case "paused":
      return "已暂停";
    case "waiting_user":
      return "待处理";
    case "awaiting_completion":
      return "待完成确认";
    case "completed":
      return "已完成";
    case "cancelled":
      return "已取消";
    default:
      return "计划与目标";
  }
}

function goalBannerDetail(goal: Goal | null): string {
  if (!goal) return "";
  const completed = goal.steps.filter((step) => step.status === "completed").length;
  const current = goal.steps.find((step) =>
    step.status === "in_progress" || step.status === "blocked",
  );
  if (current) {
    return `第 ${current.position + 1} 步 · ${current.title}`;
  }
  if (goal.status === "awaiting_completion") {
    return `已完成 ${completed}/${goal.steps.length} 步，等待确认`;
  }
  if (goal.status === "waiting_user" && goal.pause_reason === "checkpoint") {
    return `检查点已到达 · 已完成 ${completed}/${goal.steps.length} 步`;
  }
  return `${completed}/${goal.steps.length} 步已完成`;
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
  highlighted?: boolean;
  messages: Accessor<ChatMessage[]>;
  running: Accessor<boolean>;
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
    <View
      class={
        props.highlighted
          ? "w-full max-w-[820px] self-center rounded-xl bg-accent/55 px-3 py-2 ring-1 ring-primary/25"
          : "w-full max-w-[820px] self-center"
      }
    >
      <If
        when={props.message().role === "tool"}
        else={
          <View class={props.message().role === "user" ? "items-end" : "items-start"}>
            <View
              class={
                props.message().role === "user"
                  ? "max-w-[78%] rounded-2xl bg-accent px-4 py-3"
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
              class={
                props.message().role === "user"
                  ? "text-[15px] text-foreground"
                  : "text-[15px] text-foreground"
              }
            />
            <If when={Boolean(props.message().messageId && !props.message().streaming)}>
              <View class="mt-2 flex-row flex-wrap items-center gap-1 border-t border-border/60 pt-2">
                <If when={Boolean(props.message().text)}>
                  <Button
                    testID={`copy-message-${props.message().messageId ?? props.message().id}`}
                    onPress={() => props.onCopyMessage?.(props.message())}
                    class="h-7 rounded-lg px-2 active:bg-accent"
                  >
                    <Text class="text-[11px] text-muted-foreground">复制</Text>
                  </Button>
                </If>
                <If when={props.message().role === "user" && Boolean(props.onEditMessage)}>
                  <Button
                    testID={`edit-message-${props.message().messageId ?? props.message().id}`}
                    onPress={() => props.onEditMessage?.(props.message())}
                    class="h-7 rounded-lg px-2 active:bg-accent"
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
                    class="h-7 rounded-lg px-2 active:bg-accent"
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
                    class="h-7 rounded-lg px-2 active:bg-accent"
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
                    class="h-7 rounded-lg px-2 active:bg-accent"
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
                  <View class="flex-1" />
                  <View
                    testID={`feedback-group-${props.message().messageId ?? props.message().id}`}
                    class="flex-row items-center gap-0.5 rounded-full border border-border bg-background p-0.5"
                  >
                    <Button
                      testID={`feedback-up-${props.message().messageId ?? props.message().id}`}
                      accessibilityLabel="这个回复有帮助"
                      accessibilityState={{ selected: currentRating() === "up" }}
                      onPress={() => props.onFeedback?.(props.message(), "up")}
                      class={
                        currentRating() === "up"
                          ? "h-7 flex-row items-center gap-1 rounded-full bg-primary px-2 active:opacity-90"
                          : "h-7 flex-row items-center gap-1 rounded-full px-2 active:bg-accent"
                      }
                    >
                      <UiIcon
                        name="thumbs-up"
                        size={13}
                        color={
                          currentRating() === "up"
                            ? token("primary-foreground")
                            : token("muted-foreground")
                        }
                      />
                      <Text
                        class={
                          currentRating() === "up"
                            ? "text-[11px] text-primary-foreground"
                            : "text-[11px] text-muted-foreground"
                        }
                      >
                        {currentRating() === "up" ? "已赞" : "有帮助"}
                      </Text>
                    </Button>
                    <Button
                      testID={`feedback-down-${props.message().messageId ?? props.message().id}`}
                      accessibilityLabel="这个回复需要改进"
                      accessibilityState={{ selected: currentRating() === "down" }}
                      onPress={() => props.onFeedback?.(props.message(), "down")}
                      class={
                        currentRating() === "down"
                          ? "h-7 flex-row items-center gap-1 rounded-full bg-destructive px-2 active:opacity-90"
                          : "h-7 flex-row items-center gap-1 rounded-full px-2 active:bg-destructive/10"
                      }
                    >
                      <UiIcon
                        name="thumbs-down"
                        size={13}
                        color={
                          currentRating() === "down"
                            ? token("primary-foreground")
                            : token("muted-foreground")
                        }
                      />
                      <Text
                        class={
                          currentRating() === "down"
                            ? "text-[11px] text-white"
                            : "text-[11px] text-muted-foreground"
                        }
                      >
                        {currentRating() === "down" ? "已踩" : "需改进"}
                      </Text>
                    </Button>
                  </View>
                </If>
              </View>
              <If when={Boolean(currentRating())}>
                <Text
                  testID={`feedback-status-${props.message().messageId ?? props.message().id}`}
                  class={
                    currentRating() === "down"
                      ? "mt-1.5 text-[11px] text-destructive"
                      : "mt-1.5 text-[11px] text-muted-foreground"
                  }
                >
                  {currentRating() === "down"
                    ? "已记录反馈：这个回复需要改进"
                    : "已记录反馈：这个回复有帮助"}
                </Text>
              </If>
            </If>
            </View>
          </View>
        }
      >
        <If when={Boolean(props.message().toolGroup)}>
          <ToolGroupRow
            message={props.message}
            messages={props.messages}
            running={props.running}
            onToggleTool={props.onToggleTool}
          />
        </If>
        <If
          when={
            !props.message().toolGroup
          }
        >
          <ToolRow
            message={props.message}
            messages={props.messages}
            running={props.running}
            onToggle={props.onToggleTool}
          />
        </If>
        <If
          when={
            !props.message().toolGroup &&
            (props.message().sources?.length ?? 0) > 0
          }
        >
          <SourcesRow message={props.message} />
        </If>
      </If>
    </View>
  );
}

function toolDisplayTitle(message: ChatMessage): string {
  const tool = message.toolName ?? "";
  if (tool === "reasoning") return "思考过程";
  if (message.toolSummary?.trim()) return message.toolSummary.trim();
  if (tool === "computer_exec") return "执行命令";
  if (tool === "computer_fs") return "文件操作";
  if (tool === "browser") return "浏览器操作";
  if (tool === "web_search" || tool === "deep_research") return "搜索";
  if (tool === "web_fetch") return "读取网页";
  if (tool.startsWith("github_")) return "GitHub 操作";
  const title = message.title ?? "执行过程";
  if (title === "reasoning") return "思考过程";
  return title;
}

function toolEmoji(message: ChatMessage): string {
  const tool = message.toolName ?? "";
  if (tool === "reasoning") return "🧠";
  if (tool === "computer_exec" || tool === "computer_fs") return "💻";
  if (tool === "browser") return "🌐";
  if (tool === "web_search" || tool === "deep_research" || tool === "web_fetch") {
    return "🔍";
  }
  if (tool.startsWith("github_")) return "🐙";
  if (tool.includes("image") || tool.includes("video")) return "🎨";
  if (tool.includes("knowledge") || tool === "search_knowledge") return "📚";
  if (tool.includes("memory")) return "🧩";
  if (tool.includes("mcp")) return "🔌";
  const title = message.title ?? "";
  if (title === "reasoning") return "🧠";
  if (title.startsWith("tool.call")) {
    const lower = title.toLowerCase();
    if (lower.includes("web_search") || lower.includes("deep_research")) return "🔍";
    if (lower.includes("computer_exec") || lower.includes("computer_fs")) return "💻";
    if (lower.includes("browser")) return "🌐";
    if (lower.includes("generate_image") || lower.includes("edit_image")) return "🎨";
    if (lower.includes("generate_video") || lower.includes("edit_video")) return "🎬";
    if (lower.includes("knowledge")) return "📚";
    if (lower.includes("memory")) return "🧩";
    if (lower.includes("mcp")) return "🔌";
    return "🛠️";
  }
  if (title.startsWith("tool.result")) {
    return title.includes("失败") ? "⚠️" : "✅";
  }
  if (title.startsWith("sources")) return "🔍";
  if (title.startsWith("subrun")) return "🤖";
  if (title.startsWith("image")) return "🖼️";
  if (title.startsWith("video")) return "🎬";
  if (title.startsWith("file") || title.startsWith("attachment")) return "📎";
  return "🧩";
}

function interactionStep(
  message: ChatMessage,
  messages: ChatMessage[],
): { index: number; total: number } {
  const position = messages.findIndex((item) => item.id === message.id);
  if (position < 0) return { index: 1, total: 1 };
  const sameProcess = (item: ChatMessage): boolean =>
    item.role === "tool" &&
    (!message.messageId || item.messageId === message.messageId);
  let start = position;
  while (start > 0 && sameProcess(messages[start - 1])) start -= 1;
  let end = position;
  while (end + 1 < messages.length && sameProcess(messages[end + 1])) end += 1;
  return { index: position - start + 1, total: end - start + 1 };
}

function interactionStatus(
  message: ChatMessage,
  messages: ChatMessage[],
  running: boolean,
): { label: string; tone: "active" | "success" | "error" | "idle" } {
  if (message.toolStatus === "error") {
    return { label: "失败", tone: "error" };
  }
  if (message.toolStatus === "success") {
    return { label: "已完成", tone: "success" };
  }
  if (message.toolStatus === "approval") {
    return { label: "等待批准", tone: "idle" };
  }
  if (message.toolStatus === "running") {
    return message.toolName === "reasoning"
      ? { label: "思考中", tone: "active" }
      : { label: "调用中", tone: "active" };
  }
  if (message.toolStatus === "pending") {
    return { label: running ? "调用中" : "待返回", tone: running ? "active" : "idle" };
  }
  const title = message.title ?? "";
  if (title === "reasoning") {
    const live = running && message.id.startsWith("reasoning-");
    return live
      ? { label: "思考中", tone: "active" }
      : { label: "已完成", tone: "success" };
  }
  if (title.startsWith("tool.call")) {
    const callId = title.includes(" · ")
      ? title.split(" · ").pop() ?? ""
      : message.id.startsWith("tool-call-")
        ? message.id.slice("tool-call-".length)
        : "";
    const result = callId
      ? messages.find(
          (item) =>
            item.title?.startsWith("tool.result") &&
            (item.id.includes(callId) || item.title.includes(callId)),
        )
      : undefined;
    if (result) {
      return result.title?.includes("失败")
        ? { label: "失败", tone: "error" }
        : { label: "已完成", tone: "success" };
    }
    return running
      ? { label: "调用中", tone: "active" }
      : { label: "待返回", tone: "idle" };
  }
  if (title.startsWith("tool.result")) {
    return title.includes("失败")
      ? { label: "失败", tone: "error" }
      : { label: "已完成", tone: "success" };
  }
  if (title.startsWith("subrun.started")) {
    const child = title.split(" · ").pop() ?? "";
    const finished = messages.some(
      (item) =>
        item.title?.startsWith("subrun.finished") &&
        (!child || item.title.includes(child)),
    );
    if (finished) return { label: "已完成", tone: "success" };
    return running
      ? { label: "运行中", tone: "active" }
      : { label: "已排队", tone: "idle" };
  }
  if (title.startsWith("subrun.finished")) {
    return title.includes("failed")
      ? { label: "失败", tone: "error" }
      : { label: "已完成", tone: "success" };
  }
  return { label: "已完成", tone: "success" };
}

function interactionDetailLabel(message: ChatMessage): string {
  const tool = message.toolName ?? "";
  if (tool === "computer_exec") return "Shell";
  if (tool === "computer_fs") return "文件";
  if (tool === "browser") return "浏览器";
  if (tool === "web_search" || tool === "deep_research" || tool === "web_fetch") {
    return "搜索";
  }
  if (tool === "reasoning") return "思考日志";
  if (tool.startsWith("github_")) return "GitHub";
  const title = message.title ?? "";
  if (title === "reasoning") return "思考日志";
  if (title.startsWith("tool.call")) return "调用参数";
  if (title.startsWith("tool.result")) return "返回日志";
  if (title.startsWith("subrun")) return "子任务日志";
  return "明细日志";
}

function markdownCodeBlock(language: string, content: string): string {
  const runs = content.match(/`+/g) ?? [];
  const longest = runs.reduce((max, run) => Math.max(max, run.length), 0);
  const fence = "`".repeat(Math.max(3, longest + 1));
  return `${fence}${language}\n${content}\n${fence}`;
}

function ToolGroupRow(props: {
  message: () => ChatMessage;
  messages: Accessor<ChatMessage[]>;
  running: Accessor<boolean>;
  onToggleTool: (id: string) => void;
}) {
  const expanded = signal(false);
  const openStepId = signal<string | null>(null);
  const steps = (): ChatMessage[] => props.message().toolGroup ?? [];
  const active = (): boolean =>
    steps().some(
      (step) =>
        step.toolStatus === "pending" ||
        step.toolStatus === "running" ||
        step.toolStatus === "approval",
    );
  const hasError = (): boolean =>
    steps().some((step) => step.toolError || step.toolStatus === "error");
  const completed = (): number =>
    steps().filter(
      (step) =>
        step.toolStatus !== "pending" &&
        step.toolStatus !== "running" &&
        step.toolStatus !== "approval",
    ).length;
  const allShell = (): boolean =>
    steps().length > 0 &&
    steps().every((step) => step.toolName === "computer_exec");
  const allReasoning = (): boolean =>
    steps().length > 0 &&
    steps().every((step) => step.toolName === "reasoning");
  const title = (): string => {
    if (active()) {
      return allShell()
        ? `正在运行 ${completed()}/${steps().length} 条命令`
        : `正在执行 ${completed()}/${steps().length} 步`;
    }
    if (allShell()) return `已运行 ${steps().length} 条命令`;
    if (allReasoning()) return `思考过程 · ${steps().length} 步`;
    return `执行过程 · ${steps().length} 步`;
  };
  const statusLabel = (): string => {
    if (active()) return "执行中";
    return hasError() ? "部分失败" : "已完成";
  };

  return (
    <View testID={`tool-group-${props.message().id}`} class="gap-1">
      <Button
        testID={`tool-group-toggle-${props.message().id}`}
        accessibilityState={{ expanded: expanded() }}
        onPress={() => expanded.update((value) => !value)}
        class="w-full flex-row items-center gap-2 rounded-[8px] px-1 py-1 text-left active:bg-muted"
      >
        <Text class="text-[13px]">
          {allShell() ? "💻" : allReasoning() ? "🧠" : "🛠️"}
        </Text>
        <Text
          class="min-w-0 flex-1 text-xs font-medium text-muted-foreground"
          style={{ numberOfLines: 1 }}
        >
          {title()}
        </Text>
        <Text
          testID={`tool-group-status-${props.message().id}`}
          class={
            hasError()
              ? "text-[10px] text-destructive"
              : active()
                ? "text-[10px] text-primary"
                : "text-[10px] text-muted-foreground"
          }
        >
          {statusLabel()}
        </Text>
        <Text class="text-xs text-muted-foreground">
          {expanded() ? "▾" : "▸"}
        </Text>
      </Button>
      <If when={expanded()}>
        <View class="ml-2 gap-1 border-l border-border/70 pl-2">
          <Each
            of={steps()}
            key={(step) => step.id}
          >
            {(step, index) => (
              <ToolRow
                message={step}
                messages={props.messages}
                running={props.running}
                onToggle={(id) =>
                  openStepId.update((current) =>
                    current === id ? null : id,
                  )
                }
                grouped
                stepIndex={index() + 1}
                stepTotal={steps().length}
                forceExpanded={openStepId() === step().id}
              />
            )}
          </Each>
        </View>
      </If>
    </View>
  );
}

function ReasoningDetail(props: { message: Accessor<ChatMessage> }) {
  const scrollTop = signal(0);
  const overflowing = signal(false);
  const follow = signal(true);
  let scrollRef: ScrollRef | null = null;
  let previousScrollTop = 0;

  const text = (): string =>
    props.message().toolInput?.trim() ||
    props.message().detail?.trim() ||
    "";

  effect(() => {
    const length = text().length;
    if (!props.message().streaming || !follow() || length === 0) return;
    setTimeout(() => {
      if (follow()) scrollRef?.scrollToEnd({ animated: false });
    }, 0);
  });

  const returnToStart = (): void => {
    follow.set(false);
    scrollTop.set(0);
    scrollRef?.scrollTo({ x: 0, y: 0, animated: true });
  };

  return (
    <View class="relative overflow-hidden rounded-[6px] border border-border bg-background">
      <View class="border-b border-border px-2.5 py-1.5">
        <Text class="text-[11px] font-medium text-muted-foreground">思考日志</Text>
      </View>
      <Scroll
        ref={(node) => {
          scrollRef = node;
        }}
        testID={`reasoning-scroll-${props.message().id}`}
        style={{
          maxHeight: Math.min(360, Math.floor(windowSize().height * 0.45)),
        }}
        onScroll={(event) => {
          const y = event.offset.y;
          scrollTop.set(y);
          overflowing.set(
            event.contentSize.height > event.size.height + 1,
          );
          if (props.message().streaming && y < previousScrollTop - 1) {
            follow.set(false);
          }
          previousScrollTop = y;
        }}
      >
        <View class="p-2.5 pr-28">
          <Text
            testID={`tool-detail-${props.message().id}`}
            class="font-mono text-[11px] leading-relaxed text-foreground"
          >
            {text()}
          </Text>
        </View>
      </Scroll>
      <If when={overflowing() && scrollTop() > 24}>
        <View class="absolute right-2 top-2">
          <Button
            testID={`reasoning-return-${props.message().id}`}
            accessibilityLabel="回到思考开头"
            onPress={returnToStart}
            class="h-7 flex-row items-center gap-1 rounded-[6px] border border-border bg-popover px-2 shadow-sm active:bg-accent"
          >
            <UiIcon
              name="arrow-up-to-line"
              size={13}
              color={token("foreground")}
            />
            <Text class="text-[10px] font-medium text-foreground">
              回到开头
            </Text>
          </Button>
        </View>
      </If>
    </View>
  );
}

function ToolRow(props: {
  message: () => ChatMessage;
  messages: Accessor<ChatMessage[]>;
  running: Accessor<boolean>;
  onToggle: (id: string) => void;
  grouped?: boolean;
  stepIndex?: number;
  stepTotal?: number;
  forceExpanded?: boolean;
}) {
  const appMessage = signal<string | null>(null);
  let webView: WebViewRef | null = null;
  const collapsed = (): boolean =>
    props.forceExpanded !== undefined
      ? !props.forceExpanded
      : props.message().collapsed !== false;
  const step = (): { index: number; total: number } =>
    props.stepIndex && props.stepTotal
      ? { index: props.stepIndex, total: props.stepTotal }
      : interactionStep(props.message(), props.messages());
  const status = (): { label: string; tone: "active" | "success" | "error" | "idle" } =>
    interactionStatus(props.message(), props.messages(), props.running());
  const isShell = (): boolean =>
    props.message().toolName === "computer_exec" ||
    props.message().title?.includes("computer_exec") === true;
  const isReasoning = (): boolean =>
    props.message().toolName === "reasoning" ||
    props.message().title === "reasoning";
  const shellCommand = (): string =>
    props.message().toolSummary?.trim() ||
    props.message().toolInput?.trim() ||
    props.message().detail?.trim() ||
    "";
  const toolInput = (): string =>
    props.message().toolInput?.trim() ||
    (isShell() ? "" : props.message().detail?.trim() || "");
  const toolOutput = (): string =>
    props.message().toolOutput?.trim() ||
    (isShell() ? props.message().detail?.trim() || "" : "");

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
      closeOnBackdropPress: true,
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
    <View
      class={
        props.grouped
          ? "bg-transparent"
          : "rounded-(--radius) border border-border bg-muted/35"
      }
    >
      <Button
        testID={`tool-toggle-${props.message().id}`}
        onPress={() => props.onToggle(props.message().id)}
        accessibilityState={{ expanded: !collapsed() }}
        class={
          props.grouped
            ? "w-full flex-row items-center gap-2 px-1.5 py-1.5 text-left active:bg-muted"
            : "w-full flex-row items-center gap-2.5 px-3 py-2 text-left active:bg-muted"
        }
      >
        <Text class="text-[13px]">{toolEmoji(props.message())}</Text>
        <Text
          class="min-w-0 flex-1 text-[11px] font-medium text-foreground"
          style={{ numberOfLines: 1 }}
        >
          {toolDisplayTitle(props.message())}
        </Text>
        <View
          class={
            status().tone === "active"
              ? "rounded-full bg-primary/10 px-2 py-0.5"
              : status().tone === "error"
                ? "rounded-full bg-destructive/10 px-2 py-0.5"
                : "rounded-full bg-background px-2 py-0.5"
          }
        >
          <Text
            testID={`tool-status-${props.message().id}`}
            class={
              status().tone === "active"
                ? "text-[10px] font-medium text-primary"
                : status().tone === "error"
                  ? "text-[10px] font-medium text-destructive"
                  : "text-[10px] text-muted-foreground"
            }
          >
            {status().label}
          </Text>
        </View>
        <If when={!props.grouped}>
          <Text
            testID={`tool-progress-${props.message().id}`}
            class="text-[10px] text-muted-foreground"
          >
            步骤 {step().index}/{step().total}
          </Text>
        </If>
        <Text class="text-xs text-muted-foreground">
          {collapsed() ? "▸" : "▾"}
        </Text>
      </Button>
      <If when={!collapsed()}>
        <View
          class={
            props.grouped
              ? "gap-2 px-1.5 pb-2 pt-1"
              : "gap-2 border-t border-border px-3 py-3"
          }
        >
          <If
            when={isShell()}
            else={
              <If
                when={isReasoning()}
                else={
                  <View class="gap-2">
                    <View class="flex-row items-center gap-2">
                      <Text class="text-[11px] font-medium text-muted-foreground">
                        {interactionDetailLabel(props.message())}
                      </Text>
                      <View class="flex-1" />
                      <Text class="text-[10px] text-muted-foreground">
                        {status().label}
                      </Text>
                    </View>
                    <If when={Boolean(toolInput())}>
                      <View class="rounded-[6px] border border-border bg-background p-2.5">
                        <Text
                          testID={`tool-detail-${props.message().id}`}
                          class="font-mono text-[11px] leading-relaxed text-foreground"
                        >
                          {toolInput()}
                        </Text>
                      </View>
                    </If>
                    <If when={Boolean(toolOutput())}>
                      <View class="rounded-[6px] border border-border bg-background p-2.5">
                        <Text
                          testID={`tool-output-${props.message().id}`}
                          class="font-mono text-[11px] leading-relaxed text-foreground"
                        >
                          {toolOutput()}
                        </Text>
                      </View>
                    </If>
                    <If
                      when={
                        !toolInput() &&
                        !toolOutput() &&
                        Boolean(props.message().detail)
                      }
                    >
                      <View class="rounded-[6px] border border-border bg-background p-2.5">
                        <Text
                          testID={`tool-detail-${props.message().id}`}
                          class="font-mono text-[11px] leading-relaxed text-foreground"
                        >
                          {props.message().detail ?? ""}
                        </Text>
                      </View>
                    </If>
                  </View>
                }
              >
                <ReasoningDetail message={props.message} />
              </If>
            }
          >
            <View class="overflow-hidden rounded-[8px] border border-border bg-muted/35">
              <View class="flex-row items-center justify-between gap-2 border-b border-border bg-muted/60 px-2.5 py-1.5">
                <Text class="text-[11px] font-medium text-foreground">Shell</Text>
                <Text class="text-[10px] text-muted-foreground">
                  {status().label}
                </Text>
              </View>
              <View class="bg-background/80 px-2 py-1.5">
                <TextView
                  markdown={markdownCodeBlock(
                    "sh",
                    `$ ${shellCommand()}`,
                  )}
                  options={{ streaming: false }}
                  selectable
                />
              </View>
              <If when={Boolean(toolOutput())}>
                <View class="border-t border-border bg-background px-2 py-1.5">
                  <TextView
                    markdown={markdownCodeBlock("text", toolOutput())}
                    options={{ streaming: false }}
                    selectable
                  />
                </View>
              </If>
              <View class="flex-row items-center justify-end gap-1 border-t border-border bg-muted/25 px-2.5 py-1.5">
                <Text
                  testID={`tool-detail-${props.message().id}`}
                  class={
                    status().tone === "error"
                      ? "text-[10px] text-destructive"
                      : "text-[10px] text-muted-foreground"
                  }
                >
                  {status().tone === "error"
                    ? "✕ 失败"
                    : status().tone === "active"
                      ? "… 执行中"
                      : "✓ 成功"}
                </Text>
              </View>
            </View>
          </If>
          <If
            when={
              Boolean(props.grouped) &&
              (props.message().sources?.length ?? 0) > 0
            }
          >
            <SourcesRow message={props.message} />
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
