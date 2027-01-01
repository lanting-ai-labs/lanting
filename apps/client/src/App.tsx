import {
  AudioPlayer,
  cleanup,
  Clipboard,
  effect,
  keyboardFrame,
  Notifications,
  openUrl,
  Picker,
  Scroll,
  signal,
  Storage,
  Text,
  token,
  untracked,
  View,
  windowSize,
} from "nsh";
import { AlertDialog, Button, Dialog, Editor, Input, Select, TextView } from "nsh/base";
import { Application } from "nsh/desktop";

import {
  ApiError,
  cancelRun,
  bulkSessions,
  clearToken,
  createArtifact,
  createArtifactComment,
  createArtifactExport,
  createArtifactShare,
  createBranch,
  createProject,
  createProjectShare,
  createPrompt,
  createRun,
  createSession,
  createSessionShare,
  createUserFileExport,
  decideApproval,
  deleteArtifact,
  deleteArtifactComment,
  deletePrompt,
  deleteProject,
  deleteSession,
  exportSession,
  forkSessionShare,
  getAuthConfig,
  getMe,
  getRunTree,
  getSpaceSettings,
  getTeamConfig,
  getSessionDraft,
  getSessionFamily,
  getUsage,
  importArtifactShare,
  importProjectShare,
  importTaskShare,
  listAgents,
  listArtifacts,
  listArtifactComments,
  listArtifactShares,
  listArtifactVersions,
  listCollections,
  listGoals,
  listMessageAuthors,
  listMessageFeedback,
  listMcpServers,
  listMembers,
  listNotifications,
  listRunApprovals,
  listSessionShares,
  listSessionParticipants,
  listSessionReads,
  listMessages,
  listSessionTurns,
  listModels,
  listPlans,
  markAllNotificationsRead,
  markNotificationRead,
  markSessionRead,
  listPrompts,
  listProjects,
  listProjectShares,
  listProjectMembers,
  listSessions,
  listUserFiles,
  lockSession,
  predictSessionMessage,
  readActiveSpace,
  readToken,
  SESSION_PAGE_SIZE,
  searchSessions,
  saveSessionDraft,
  sendSessionMessage,
  revokeProjectShare,
  revokeArtifactShare,
  revokeSessionShare,
  restoreArtifactVersion,
  resolveArtifactComment,
  removeProjectMember,
  remixSite,
  setProjectMember,
  setLockedChatUnlockToken,
  setMessageFeedback,
  updateArtifact,
  updateProject,
  updateSession,
  writeActiveSpace,
  writeToken,
} from "./api";
import type {
  Agent,
  Approval,
  Artifact,
  ArtifactComment,
  ArtifactShare,
  ArtifactVersion,
  Collection,
  FeedbackRating,
  Goal,
  GoalRunOptions,
  Membership,
  Member,
  Message as StoredMessage,
  MessageAuthor,
  NotificationItem,
  ModelInfo,
  McpServer,
  Project,
  ProjectMember,
  ProjectShare,
  PromptTemplate,
  PermissionMode,
  Plan,
  ReasoningEffort,
  Run,
  RunAttachment,
  RunTreeNode,
  Session,
  SessionFamilyMember,
  SessionParticipant,
  SessionReadCursor,
  SessionShare,
  SessionTurn,
  UsageSummary,
  UserFile,
  WorkspacePlugin,
} from "./api";
import {
  clearOidcSession,
  completeWebOidcCallback,
  subscribeAuthToken,
  watchOidcCallbacks,
} from "./auth";
import {
  AGENT_STORAGE_KEY,
  MODEL_STORAGE_KEY,
  PERMISSION_MODE_STORAGE_KEY,
  REASONING_STORAGE_KEY,
  apiBaseUrl,
  ensureClientConfigLoaded,
  loadLocalProjectWorkspace,
  saveLocalProjectWorkspace,
} from "./config";
import { openArtifactCollab } from "./collab";
import type { ArtifactCollabConnection } from "./collab";
import {
  presenceLabel,
  rebaseLocalEdit,
  withParticipantCursor,
} from "./collab-protocol";
import type { CollabParticipant, CursorPosition } from "./collab-protocol";
import { describeError, formatDetail, modelKey, sortSessions } from "./format";
import type { ChatAttachment, ChatMessage } from "./format";
import { audioMime, documentMime, isDocumentMime, videoMime } from "./file-types";
import {
  storedMessagesToChat,
  toolResultFields,
  toolSummaryFromArgs,
} from "./messages";
import { activateExtensions } from "./extensions";
import { workspacePluginCommands } from "./plugins";
import type { PluginCommand } from "./plugins";
import {
  mergeDictation,
  speakableText,
  speechAvailable,
  SpeechPlayer,
  SpeechStream,
  startDictation,
} from "./voice";
import type { Dictation } from "./voice";
import { DeltaBuffer, subscribeRun } from "./sse";
import type { RunEvent, RunSubscription } from "./sse";
import {
  parseSpeechLanguage,
  parseTtsVoice,
  speechLocale,
} from "./personalization";
import type { SpeechLanguage, TtsVoice } from "./personalization";
import {
  getActiveAccountId,
  loadAccounts,
  loadRefreshToken,
  rememberActiveAccount,
  removeRefreshToken,
  removeStoredAccount,
  storeRefreshToken,
  switchStoredAccount,
} from "./vault";
import type { StoredAccount } from "./vault";
import { ChatPanel } from "./components/ChatPanel";
import { AccessGate } from "./components/AccessGate";
import type { ChatSendMode, QueuedChatMessage } from "./components/ChatPanel";
import type { ComposerContextController } from "./components/ComposerContextPicker";
import type { MobileSection } from "./components/MobileTabs";
import { PulsePanel } from "./components/PulsePanel";
import { ActivityPanel } from "./components/ActivityPanel";
import { GlobalSearchPanel } from "./components/GlobalSearchPanel";
import { LockedChatsPanel } from "./components/LockedChatsPanel";
import { McpAccountPanel } from "./components/McpAccountPanel";
import { NotificationsPanel } from "./components/NotificationsPanel";
import { SessionSidebar } from "./components/SessionSidebar";
import { SessionInfoPanel } from "./components/SessionInfoPanel";
import { SettingsPanel } from "./components/SettingsPanel";
import type { SettingsTab } from "./components/SettingsPanel";
import { SpacePanel } from "./components/SpacePanel";
import type { SpaceTab } from "./components/SpacePanel";
import { SitePanel } from "./components/SitePanel";
import { TasksPanel } from "./components/TasksPanel";
import { PlanGoalPanel } from "./components/PlanGoalPanel";
import { TopBar } from "./components/TopBar";

const NARROW_BREAKPOINT = 720;
const MAX_QUEUED_MESSAGES = 20;
let addAccountBackupToken: string | null = null;
let addAccountBackupRefresh: string | null = null;

interface QueuedMessage extends QueuedChatMessage {
  model: string | null;
  agentId: string | null;
  reasoningEffort: ReasoningEffort | null;
  permissionMode: PermissionMode;
  mcpAccounts: Array<{ server_id: string; connection_id: string }>;
  knowledgeCollectionIds: string[];
}

type DispatchResult = "started" | "cancelled" | "failed";
type MessageLoadOutcome = "loaded" | "exhausted" | "failed" | "cancelled";

function shareTokenFromInput(raw: string): string | null {
  const path = (raw.trim().split(/[?#]/, 1)[0] ?? "").replace(/\/+$/, "");
  const parts = path.split("/").filter(Boolean);
  let candidate = parts[parts.length - 1] ?? "";
  if (candidate === "json") candidate = parts[parts.length - 2] ?? "";
  return /^[0-9a-f]{32,128}$/i.test(candidate) ? candidate : null;
}

function projectShareTokenFromInput(raw: string): string | null {
  const path = (raw.trim().split(/[?#]/, 1)[0] ?? "").replace(/\/+$/, "");
  if (!/(?:^|\/)project-shares\//i.test(path)) return null;
  return shareTokenFromInput(raw);
}

function artifactShareTokenFromInput(raw: string): string | null {
  const path = (raw.trim().split(/[?#]/, 1)[0] ?? "").replace(/\/+$/, "");
  if (!/(?:^|\/)artifact-shares\//i.test(path)) return null;
  return shareTokenFromInput(raw);
}

function taskShareTokenFromInput(raw: string): string | null {
  const path = (raw.trim().split(/[?#]/, 1)[0] ?? "").replace(/\/+$/, "");
  if (!/(?:^|\/)task-shares\//i.test(path)) return null;
  return shareTokenFromInput(raw);
}

function siteSlugFromInput(raw: string): string | null {
  const path = (raw.trim().split(/[?#]/, 1)[0] ?? "").replace(/\/+$/, "");
  if (!/(?:^|\/)sites\//i.test(path)) return null;
  return shareTokenFromInput(raw);
}

async function fileToDataUrl(file: File, fallbackMime: string): Promise<string> {
  const mime = file.type || fallbackMime || "image/jpeg";
  return `data:${mime};base64,${await fileToBase64(file)}`;
}

async function fileToBase64(file: File): Promise<string> {
  const bytes = new Uint8Array(await file.arrayBuffer());
  let binary = "";
  for (let offset = 0; offset < bytes.length; offset += 0x8000) {
    const chunk = bytes.subarray(offset, Math.min(offset + 0x8000, bytes.length));
    for (const byte of chunk) binary += String.fromCharCode(byte);
  }
  return btoa(binary);
}

function toRunAttachment(attachment: ChatAttachment): RunAttachment {
  if (attachment.type === "file" && attachment.fileId) {
    return {
      type: "file",
      file_id: attachment.fileId,
    };
  }
  if (attachment.type === "image") {
    return {
      type: "image",
      name: attachment.name,
      mime: attachment.mime,
      url: attachment.url ?? "",
    };
  }
  if (attachment.type === "document") {
    return {
      type: "document",
      name: attachment.name,
      mime: attachment.mime,
      data_base64: attachment.dataBase64 ?? "",
    };
  }
  if (attachment.type === "audio") {
    return {
      type: "audio",
      name: attachment.name,
      mime: attachment.mime,
      data_base64: attachment.dataBase64 ?? "",
    };
  }
  if (attachment.type === "video") {
    return {
      type: "video",
      name: attachment.name,
      mime: attachment.mime,
      data_base64: attachment.dataBase64 ?? "",
    };
  }
  return {
    type: "text",
    name: attachment.name,
    mime: attachment.mime,
    text: attachment.text ?? "",
  };
}

function artifactDefaults(text: string): {
  title: string;
  kind: "document" | "code";
  language: string;
} {
  const lines = text
    .split(/\r?\n/)
    .map((line) => line.trim())
    .filter(Boolean);
  const first = (lines.find((line) => !line.startsWith("```")) ?? "Untitled artifact")
    .replace(/^#+\s*/, "")
    .slice(0, 60);
  const fence = text.match(/```([A-Za-z0-9_+-]+)/);
  if (fence) {
    return { title: first || "Code artifact", kind: "code", language: fence[1] };
  }
  return { title: first || "Document artifact", kind: "document", language: "markdown" };
}

interface ArtifactSlide {
  title: string;
  body: string;
}

function parseArtifactSlides(content: string): ArtifactSlide[] {
  try {
    const parsed = JSON.parse(content) as { slides?: unknown };
    if (!parsed || !Array.isArray(parsed.slides)) {
      return [{ title: "", body: "" }];
    }
    const slides = parsed.slides.map((item) => {
      const slide =
        item && typeof item === "object" ? (item as Record<string, unknown>) : {};
      return {
        title: typeof slide.title === "string" ? slide.title : "",
        body: typeof slide.body === "string" ? slide.body : "",
      };
    });
    return slides.length > 0 ? slides : [{ title: "", body: "" }];
  } catch {
    return [{ title: "", body: "" }];
  }
}

function serializeArtifactSlides(slides: ArtifactSlide[]): string {
  return JSON.stringify({ slides }, null, 2);
}

function artifactKindLabel(kind: "auto" | Artifact["kind"]): string {
  switch (kind) {
    case "code":
      return "代码";
    case "presentation":
      return "演示文稿";
    case "document":
      return "文档";
    default:
      return "自动";
  }
}

export function App() {
  Application.setQuitMode("lastWindowClosed");
  cleanup(
    Application.on("lastWindowClosed", () => {
      Application.quit();
    }),
  );
  const sessions = signal<Session[]>([]);
  const lockedSessions = signal<Session[]>([]);
  const lockedChatsOpen = signal(false);
  const activeSessionId = signal<string | null>(null);
  const branchRootId = signal<string | null>(null);
  const branchFamily = signal<SessionFamilyMember[]>([]);
  const projects = signal<Project[]>([]);
  const activeProjectId = signal<string | null>(null);
  const activeLocalProjectPath = signal<string | null>(null);
  const projectShareOpen = signal(false);
  const projectShareTarget = signal<Project | null>(null);
  const projectShares = signal<ProjectShare[]>([]);
  const projectShareUrl = signal<string | null>(null);
  const projectShareMessage = signal<string | null>(null);
  const projectShareBusy = signal(false);
  const projectMembersOpen = signal(false);
  const projectMembersTarget = signal<Project | null>(null);
  const projectMembers = signal<ProjectMember[]>([]);
  const projectMemberCandidates = signal<Member[]>([]);
  const projectMemberRole = signal<"editor" | "viewer">("editor");
  const projectMembersMessage = signal<string | null>(null);
  const projectMembersBusy = signal(false);
  const showArchived = signal(false);
  const searchQuery = signal("");
  const models = signal<ModelInfo[]>([]);
  const mcpServers = signal<McpServer[]>([]);
  const teamPlugins = signal<WorkspacePlugin[]>([]);
  const extensionCommands = signal<PluginCommand[]>([]);
  const selectedMcpAccounts = signal<Record<string, string>>({});
  const selectedKnowledgeCollectionIds = signal<string[]>([]);
  const composerCollections = signal<Collection[]>([]);
  const composerFiles = signal<UserFile[]>([]);
  const composerCollectionsLoading = signal(false);
  const composerFilesLoading = signal(false);
  const composerCollectionsError = signal<string | null>(null);
  const composerFilesError = signal<string | null>(null);
  const mcpAccountsOpen = signal(false);
  const spaces = signal<Membership[]>([]);
  const activeSpace = signal<string | null>(null);
  const needsAuth = signal(false);
  const authGateMode = signal<"login" | "add-account">("login");
  const experimental = signal(true);
  const selectedModel = signal<string | null>(null);
  const workspaceDefaultModel = signal<string | null>(null);
  const agents = signal<Agent[]>([]);
  const selectedAgentId = signal<string | null>(null);
  const reasoningEffort = signal<ReasoningEffort | null>(null);
  const permissionMode = signal<PermissionMode>("request");
  const maxToolSteps = signal<number>(0);
  const pluginExtensionApi = {
    version: "1.0",
    registerComposerCommand(input: {
      id: string;
      title?: string;
      description?: string;
      prompt: string;
      pluginName?: string;
    }): () => void {
      const id = `extension:${input.id}`;
      const command: PluginCommand = {
        id,
        pluginId: input.id,
        pluginName: input.pluginName?.trim() || "扩展",
        name: input.id,
        title: input.title?.trim() || input.id,
        description: input.description?.trim() || "",
        prompt: input.prompt,
      };
      extensionCommands.update((rows) => [
        ...rows.filter((row) => row.id !== id),
        command,
      ]);
      return () => {
        extensionCommands.update((rows) => rows.filter((row) => row.id !== id));
      };
    },
  };
  const usage = signal<UsageSummary | null>(null);
  const accounts = signal<StoredAccount[]>([]);
  const activeAccountId = signal<string | null>(null);
  const section = signal<MobileSection>("chat");
  const sidebarCollapsed = signal(false);
  const sessionInfoOpen = signal(windowSize().width >= NARROW_BREAKPOINT);
  const settingsOpen = signal(false);
  const planGoalOpen = signal(false);
  const plans = signal<Plan[]>([]);
  const goals = signal<Goal[]>([]);
  const settingsInitialTab = signal<SettingsTab>("credentials");
  const toolPanel = signal<"chat" | "tasks">("chat");
  const hasMoreSessions = signal(false);
  const loadingMoreSessions = signal(false);
  const exportOpen = signal(false);
  const exportFormat = signal<"markdown" | "json">("markdown");
  const exportText = signal("");
  const exportMessage = signal<string | null>(null);
  const exportBusy = signal(false);
  const shareOpen = signal(false);
  const shares = signal<SessionShare[]>([]);
  const shareMessage = signal<string | null>(null);
  const shareBusy = signal(false);
  const shareUrl = signal<string | null>(null);
  const editMessage = signal<ChatMessage | null>(null);
  const editDraft = signal("");
  const editBusy = signal(false);
  const canvasOpen = signal(false);
  const siteTarget = signal<Artifact | null>(null);
  const artifacts = signal<Artifact[]>([]);
  const activeArtifactId = signal<string | null>(null);
  const artifactTitle = signal("");
  const artifactKind = signal<"auto" | Artifact["kind"]>("auto");
  const artifactLanguage = signal("markdown");
  const artifactContent = signal("");
  const selectedSlideIndex = signal(0);
  const artifactMessage = signal<string | null>(null);
  const artifactBusy = signal(false);
  const artifactDownloadBusy = signal(false);
  const artifactShareOpen = signal(false);
  const artifactShareTargetId = signal<string | null>(null);
  const artifactShares = signal<ArtifactShare[]>([]);
  const artifactShareUrl = signal<string | null>(null);
  const artifactShareMessage = signal<string | null>(null);
  const artifactShareBusy = signal(false);
  const artifactHistoryOpen = signal(false);
  const artifactHistoryTargetId = signal<string | null>(null);
  const artifactVersions = signal<ArtifactVersion[]>([]);
  const artifactHistoryMessage = signal<string | null>(null);
  const artifactHistoryBusy = signal(false);
  const artifactComments = signal<ArtifactComment[]>([]);
  const artifactCommentsOpen = signal(false);
  const artifactCommentBody = signal("");
  const artifactCommentMessage = signal<string | null>(null);
  const artifactCommentBusy = signal(false);
  const collabParticipants = signal<CollabParticipant[]>([]);
  const collabConnected = signal(false);
  const collabCanWrite = signal(false);
  const collabStatus = signal<string | null>(null);
  const displayName = signal("");
  const voiceOpen = signal(false);
  const voiceAvailable = signal(false);
  const voiceListening = signal(false);
  const voiceTranscript = signal("");
  const voiceStatus = signal<string | null>(null);
  const voiceError = signal<string | null>(null);
  const voiceAutoSpeak = signal(true);
  const voiceContinuous = signal(false);
  const speechVoice = signal<TtsVoice>("alloy");
  const speechLanguage = signal<SpeechLanguage>("auto");
  const composerDictationActive = signal(false);
  const composerDictationStarting = signal(false);
  const composerDictationStopping = signal(false);
  const composerDictationError = signal<string | null>(null);
  const speaking = signal(false);
  const prompts = signal<PromptTemplate[]>([]);
  const promptOpen = signal(false);
  const promptTitle = signal("");
  const promptMessage = signal<string | null>(null);
  const promptBusy = signal(false);
  const pulseOpen = signal(false);
  const activityOpen = signal(false);
  const searchOpen = signal(false);
  const notifications = signal<NotificationItem[]>([]);
  const notificationsOpen = signal(false);
  const spaceOpen = signal(false);
  const spaceInitialTab = signal<SpaceTab>("pages");
  const systemNotificationPermission = signal("default");

  const messages = signal<ChatMessage[]>([]);
  const messageHasMore = signal(false);
  const messageLoadingMore = signal(false);
  const sessionTurns = signal<SessionTurn[]>([]);
  const sessionTurnTotal = signal(0);
  const sessionTurnsHasMore = signal(false);
  const sessionTurnsLoading = signal(false);
  const draft = signal("");
  const pendingAttachments = signal<ChatAttachment[]>([]);
  const queuedMessages = signal<QueuedMessage[]>([]);
  const feedback = signal<Record<string, FeedbackRating>>({});
  const errorText = signal<string | null>(null);
  const statusText = signal<string | null>(null);
  const contextNotice = signal<string | null>(null);
  const running = signal(false);
  const currentRunId = signal<string | null>(null);
  const approvals = signal<Approval[]>([]);
  const runTree = signal<RunTreeNode[]>([]);
  const sessionParticipants = signal<SessionParticipant[]>([]);
  const sessionReadCursors = signal<SessionReadCursor[]>([]);
  const prediction = signal<string | null>(null);

  let subscription: RunSubscription | null = null;
  let deltaBuffer: DeltaBuffer | null = null;
  let composerContextEpoch = 0;
  let composerCollectionsRequested = false;
  let composerFilesRequested = false;
  let activeAssistantId: string | null = null;
  let dictation: Dictation | null = null;
  let inlineDictation: Dictation | null = null;
  let inlineDictationGeneration = 0;
  let inlineDictationBase = "";
  let inlineDictationLastText = "";
  let inlineDictationSessionId: string | null = null;
  let speechPlayer: SpeechPlayer | null = null;
  let speechStream: SpeechStream | null = null;
  let speechMutedForRun = false;
  let dictationBargeIn = false;
  let sendGeneration = 0;
  let groupPollTimer: number | null = null;
  let goalPollTimer: number | null = null;
  let notificationPollTimer: number | null = null;
  let seenNotificationIds: Set<string> | null = null;
  let collab: ArtifactCollabConnection | null = null;
  let collabArtifactId: string | null = null;
  let collabConnecting: string | null = null;
  let collabClientId = "";
  let collabBaseVersion = 0;
  let collabSeq = 0;
  let collabEditTimer: number | null = null;
  let collabPresenceTimer: number | null = null;
  let collabPendingCursor: CursorPosition | null = null;
  let collabInFlight: {
    opId: string;
    content: string;
    title: string;
    language: string;
  } | null = null;
  let collabDirty = false;
  let nextLocalId = 0;
  let nextQueuedId = 0;
  let listSeq = 0;
  let sharesSeq = 0;
  let projectSharesSeq = 0;
  let artifactsSeq = 0;
  let artifactSharesSeq = 0;
  let branchSeq = 0;
  let sessionOffset = 0;
  let messagesSeq = 0;
  let readCursorsSeq = 0;
  let loadedSessionId: string | null = null;
  let olderMessageRows: StoredMessage[] = [];
  let latestMessageRows: StoredMessage[] = [];
  let messageCursor: string | null = null;
  let olderMessagesExhausted = false;
  let messagePageLoad: Promise<MessageLoadOutcome> | null = null;
  let participantNamesById = new Map<string, string>();
  let messageAuthorById = new Map<string, string>();
  const sessionDrafts = new Map<string, string>();
  const sessionDraftDirty = new Set<string>();
  const sessionDraftTimers = new Map<string, number>();
  const sessionMessageQueues = new Map<string, QueuedMessage[]>();
  const predictionCache = new Map<string, string | null>();
  const predictionPending = new Map<string, number>();
  let predictionSeq = 0;
  let activeDraftSessionId: string | null = null;
  let draftLoadSeq = 0;

  const narrow = (): boolean => windowSize().width < NARROW_BREAKPOINT;
  const isAdmin = (): boolean => {
    const role = spaces().find((space) => space.space_id === activeSpace())?.role;
    return role === "owner" || role === "admin";
  };
  const canImport = (): boolean => {
    const role = spaces().find((space) => space.space_id === activeSpace())?.role;
    return role === "owner" || role === "admin" || role === "member";
  };

  const currentSessionTitle = (): string | null => {
    const id = branchRootId() ?? activeSessionId();
    if (!id) return null;
    const found = sessions().find((session) => session.id === id);
    if (found) return found.title || found.id;
    const locked = lockedSessions().find((session) => session.id === id);
    if (locked) return locked.title || locked.id;
    const member = branchFamily().find((item) => item.id === id) ?? branchFamily()[0];
    return member ? member.title || member.id : id;
  };

  const localId = (prefix: string): string => {
    nextLocalId += 1;
    return `${prefix}-${Date.now()}-${nextLocalId}`;
  };

  const currentQueueKey = (): string => activeSessionId() ?? "__new__";

  const syncQueuedMessages = (): void => {
    queuedMessages.set([...(sessionMessageQueues.get(currentQueueKey()) ?? [])]);
  };

  const saveDraftValue = async (sessionId: string, text: string): Promise<void> => {
    try {
      await saveSessionDraft(sessionId, text);
      if (sessionDrafts.get(sessionId) === text) {
        sessionDraftDirty.delete(sessionId);
      }
    } catch {
      // Draft persistence is best effort and stays compatible with older gateways.
    }
  };

  const flushDraftSave = (sessionId: string, text: string): void => {
    const timer = sessionDraftTimers.get(sessionId);
    if (timer !== undefined) {
      clearTimeout(timer);
      sessionDraftTimers.delete(sessionId);
    }
    if (!sessionDraftDirty.has(sessionId)) return;
    void saveDraftValue(sessionId, text);
  };

  const scheduleDraftSave = (sessionId: string, text: string): void => {
    const previous = sessionDraftTimers.get(sessionId);
    if (previous !== undefined) clearTimeout(previous);
    const timer = setTimeout(() => {
      sessionDraftTimers.delete(sessionId);
      void saveDraftValue(sessionId, sessionDrafts.get(sessionId) ?? text);
    }, 650);
    sessionDraftTimers.set(sessionId, timer);
  };

  const updateDraft = (
    value: string,
    persist = true,
    immediate = false,
  ): void => {
    draft.set(value);
    const sessionId = activeSessionId();
    if (value.trim().length > 0) {
      if (sessionId) {
        predictionCache.delete(sessionId);
        predictionPending.delete(sessionId);
      }
      predictionSeq += 1;
      prediction.set(null);
    }
    if (!persist || !sessionId) return;
    sessionDrafts.set(sessionId, value);
    sessionDraftDirty.add(sessionId);
    if (immediate) flushDraftSave(sessionId, value);
    else scheduleDraftSave(sessionId, value);
  };

  const resetInlineDictation = (): void => {
    inlineDictationGeneration += 1;
    const active = inlineDictation;
    inlineDictation = null;
    inlineDictationBase = "";
    inlineDictationLastText = "";
    inlineDictationSessionId = null;
    composerDictationActive.set(false);
    composerDictationStarting.set(false);
    composerDictationStopping.set(false);
    try {
      active?.abort();
    } catch {
      // The speech session may already have ended on its own.
    }
  };

  const cancelInlineDictation = (revert = false): void => {
    const sessionId = inlineDictationSessionId;
    const base = inlineDictationBase;
    resetInlineDictation();
    if (revert && sessionId === activeSessionId()) {
      updateDraft(base, true, true);
    }
  };

  const stopInlineDictation = (): void => {
    if (!composerDictationActive() || composerDictationStopping()) return;
    composerDictationStopping.set(true);
    inlineDictation?.stop();
  };

  const toggleInlineDictation = async (): Promise<void> => {
    if (composerDictationActive()) {
      stopInlineDictation();
      return;
    }
    if (composerDictationStarting()) return;
    composerDictationError.set(null);
    if (voiceOpen()) closeVoice();
    const seq = ++inlineDictationGeneration;
    inlineDictationSessionId = activeSessionId();
    inlineDictationBase = draft();
    inlineDictationLastText = "";
    composerDictationStarting.set(true);
    const available = await speechAvailable();
    if (seq !== inlineDictationGeneration) return;
    composerDictationStarting.set(false);
    if (!available) {
      inlineDictationSessionId = null;
      inlineDictationBase = "";
      composerDictationError.set("当前平台不支持语音听写");
      return;
    }
    composerDictationActive.set(true);
    const handle = startDictation(
      {
        onStart: () => {
          if (seq !== inlineDictationGeneration) return;
          composerDictationStarting.set(false);
          composerDictationActive.set(true);
        },
        onTranscript: (text) => {
          if (seq !== inlineDictationGeneration) return;
          inlineDictationLastText = text;
          updateDraft(mergeDictation(inlineDictationBase, text));
        },
        onEnd: (text, error) => {
          if (seq !== inlineDictationGeneration) return;
          inlineDictation = null;
          composerDictationActive.set(false);
          composerDictationStarting.set(false);
          composerDictationStopping.set(false);
          const finalText = (text || inlineDictationLastText).trim();
          if (finalText) {
            updateDraft(mergeDictation(inlineDictationBase, finalText));
          }
          if (error) {
            composerDictationError.set(error);
          } else if (!finalText) {
            composerDictationError.set("没有听到说话内容");
          }
          inlineDictationBase = "";
          inlineDictationLastText = "";
          inlineDictationSessionId = null;
        },
      },
      speechLocale(speechLanguage()),
    );
    if (seq === inlineDictationGeneration && composerDictationActive()) {
      inlineDictation = handle;
    }
  };

  const updateComposerDraft = (value: string): void => {
    composerDictationError.set(null);
    if (composerDictationActive() || composerDictationStarting()) {
      cancelInlineDictation(false);
    }
    updateDraft(value);
  };

  const commitInlineDictationForAction = (): void => {
    if (composerDictationActive() || composerDictationStarting()) {
      cancelInlineDictation(false);
    }
  };

  const discardSessionDraft = (sessionId: string): void => {
    const timer = sessionDraftTimers.get(sessionId);
    if (timer !== undefined) {
      clearTimeout(timer);
      sessionDraftTimers.delete(sessionId);
    }
    sessionDrafts.delete(sessionId);
    sessionDraftDirty.delete(sessionId);
    sessionMessageQueues.delete(sessionId);
    if (activeSessionId() === sessionId) syncQueuedMessages();
  };

  const resetDraftState = (): void => {
    cancelInlineDictation(false);
    composerDictationError.set(null);
    for (const timer of sessionDraftTimers.values()) clearTimeout(timer);
    sessionDraftTimers.clear();
    sessionDrafts.clear();
    sessionDraftDirty.clear();
    sessionMessageQueues.clear();
    queuedMessages.set([]);
    predictionCache.clear();
    predictionPending.clear();
    predictionSeq += 1;
    prediction.set(null);
    activeDraftSessionId = null;
    draftLoadSeq += 1;
    draft.set("");
  };

  const clearComposerContextData = (): void => {
    composerContextEpoch += 1;
    composerCollectionsRequested = false;
    composerFilesRequested = false;
    selectedKnowledgeCollectionIds.set([]);
    composerCollections.set([]);
    composerFiles.set([]);
    composerCollectionsLoading.set(false);
    composerFilesLoading.set(false);
    composerCollectionsError.set(null);
    composerFilesError.set(null);
  };

  const toggleKnowledgeCollection = (collectionId: string): void => {
    selectedKnowledgeCollectionIds.update((current) =>
      current.includes(collectionId)
        ? current.filter((id) => id !== collectionId)
        : [...current, collectionId],
    );
  };

  const enqueueMessage = (
    mode: ChatSendMode,
    text: string,
    attachments: ChatAttachment[],
  ): boolean => {
    const key = currentQueueKey();
    const existing = sessionMessageQueues.get(key) ?? [];
    if (existing.length >= MAX_QUEUED_MESSAGES) {
      errorText.set(`最多排队 ${MAX_QUEUED_MESSAGES} 条消息`);
      return false;
    }
    nextQueuedId += 1;
    const item: QueuedMessage = {
      id: `queued-${Date.now()}-${nextQueuedId}`,
      mode,
      text,
      attachments,
      model: selectedModel(),
      agentId: selectedAgentId(),
      reasoningEffort: selectedReasoningEffort(),
      permissionMode: permissionMode(),
      mcpAccounts: selectedMcpAccountOverrides(),
      knowledgeCollectionIds: [...selectedKnowledgeCollectionIds()],
    };
    sessionMessageQueues.set(key, [...existing, item]);
    syncQueuedMessages();
    return true;
  };

  const removeQueuedMessage = (id: string): void => {
    const key = currentQueueKey();
    const remaining = (sessionMessageQueues.get(key) ?? []).filter((item) => item.id !== id);
    if (remaining.length > 0) sessionMessageQueues.set(key, remaining);
    else sessionMessageQueues.delete(key);
    syncQueuedMessages();
  };

  const migratePendingQueue = (sessionId: string): void => {
    const pending = sessionMessageQueues.get("__new__");
    if (!pending?.length) return;
    sessionMessageQueues.set(sessionId, [
      ...(sessionMessageQueues.get(sessionId) ?? []),
      ...pending,
    ]);
    sessionMessageQueues.delete("__new__");
    syncQueuedMessages();
  };

  effect(() => {
    const next = activeSessionId();
    if (next === activeDraftSessionId) return;
    composerDictationError.set(null);
    if (
      (composerDictationActive() || composerDictationStarting()) &&
      inlineDictationSessionId !== next
    ) {
      cancelInlineDictation(false);
    }
    const previous = activeDraftSessionId;
    if (previous) {
      const value = untracked(draft);
      if (sessionDraftDirty.has(previous)) flushDraftSave(previous, value);
    }
    activeDraftSessionId = next;
    const seq = ++draftLoadSeq;
    predictionSeq += 1;
    prediction.set(next ? (predictionCache.get(next) ?? null) : null);
    queueMicrotask(() => {
      if (seq !== draftLoadSeq) return;
      syncQueuedMessages();
      if (!next) {
        draft.set("");
        return;
      }
      const cached = sessionDrafts.get(next);
      if (cached !== undefined) {
        draft.set(cached);
        return;
      }
      draft.set("");
      void getSessionDraft(next)
        .then((saved) => {
          if (
            seq !== draftLoadSeq ||
            activeSessionId() !== next ||
            sessionDraftDirty.has(next)
          ) {
            return;
          }
          sessionDrafts.set(next, saved.text);
          draft.set(saved.text);
        })
        .catch(() => {
          // A missing draft endpoint simply leaves the composer empty.
        });
    });
  });

  const appendMessage = (message: ChatMessage): void => {
    messages.update((list) => [...list, message]);
    if (message.role === "user") {
      sessionTurnTotal.update((total) => total + 1);
    }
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

  const refreshUsage = async (): Promise<void> => {
    try {
      usage.set(await getUsage());
    } catch {
      // Usage is a badge; a failed read never blocks the chat.
    }
  };

  const refreshApprovals = async (runId: string): Promise<void> => {
    try {
      approvals.set(await listRunApprovals(runId));
    } catch {
      // Approval refresh is best effort; the SSE run continues.
    }
  };

  const refreshRunTree = async (runId: string): Promise<void> => {
    try {
      runTree.set(await getRunTree(runId));
    } catch {
      // Team tree is an aid; SSE subrun cards remain the primary signal.
    }
  };

  const clearMessages = (): void => {
    messagesSeq += 1;
    readCursorsSeq += 1;
    predictionPending.clear();
    predictionSeq += 1;
    loadedSessionId = null;
    olderMessageRows = [];
    latestMessageRows = [];
    messageCursor = null;
    olderMessagesExhausted = false;
    participantNamesById = new Map();
    messageAuthorById = new Map();
    messages.set([]);
    messageHasMore.set(false);
    messageLoadingMore.set(false);
    sessionTurns.set([]);
    sessionTurnTotal.set(0);
    sessionTurnsHasMore.set(false);
    sessionTurnsLoading.set(false);
    messagePageLoad = null;
    runTree.set([]);
    feedback.set({});
    contextNotice.set(null);
    sessionParticipants.set([]);
    sessionReadCursors.set([]);
    prediction.set(null);
    if (groupPollTimer !== null) {
      clearTimeout(groupPollTimer);
      groupPollTimer = null;
    }
    if (goalPollTimer !== null) {
      clearTimeout(goalPollTimer);
      goalPollTimer = null;
    }
  };

  const isGroupChatSession = (sessionId: string | null): boolean =>
    Boolean(
      sessionId &&
        sessions().find((session) => session.id === sessionId)?.group_chat,
    );

  const upsertSessionReadCursor = (cursor: SessionReadCursor): void => {
    sessionReadCursors.update((list) => [
      ...list.filter((item) => item.user_id !== cursor.user_id),
      cursor,
    ]);
  };

  const markGroupMessageRead = (
    sessionId: string,
    messageId: string,
    readSeq?: number,
  ): void => {
    void markSessionRead(sessionId, messageId)
      .then((cursor) => {
        if (
          activeSessionId() !== sessionId ||
          (readSeq !== undefined && readSeq !== readCursorsSeq)
        ) {
          return;
        }
        upsertSessionReadCursor(cursor);
      })
      .catch(() => {
        // Read receipts are best effort and never block messaging.
      });
  };

  const loadMessageFeedback = async (sessionId: string): Promise<void> => {
    try {
      const rows = await listMessageFeedback(sessionId);
      const next: Record<string, FeedbackRating> = {};
      for (const row of rows) next[row.message_id] = row.rating;
      if (activeSessionId() === sessionId) feedback.set(next);
    } catch {
      // Feedback is optional UI state; a missing endpoint never blocks chat.
    }
  };

  const scheduleGroupPoll = (sessionId: string): void => {
    if (groupPollTimer !== null) clearTimeout(groupPollTimer);
    groupPollTimer = setTimeout(() => {
      groupPollTimer = null;
      if (activeSessionId() !== sessionId) return;
      void loadSessionMessages(sessionId, true).finally(() => {
        if (activeSessionId() === sessionId) scheduleGroupPoll(sessionId);
      });
    }, 4000);
  };

  const refreshPrediction = async (sessionId: string): Promise<void> => {
    if (running()) return;
    if (predictionCache.has(sessionId)) {
      if (activeSessionId() === sessionId) {
        prediction.set(predictionCache.get(sessionId) ?? null);
      }
      return;
    }
    if (predictionPending.has(sessionId)) return;
    const currentMessages = messages();
    const last = currentMessages[currentMessages.length - 1];
    if (!last || last.role !== "assistant") {
      predictionCache.set(sessionId, null);
      if (activeSessionId() === sessionId) prediction.set(null);
      return;
    }
    const seq = ++predictionSeq;
    predictionPending.set(sessionId, seq);
    try {
      const result = await predictSessionMessage(sessionId, {
        model: selectedModel(),
      });
      if (seq !== predictionSeq) return;
      const suggestion = result.suggestion?.trim() || null;
      predictionCache.set(sessionId, suggestion);
      if (activeSessionId() === sessionId && !running()) {
        prediction.set(suggestion);
      }
    } catch {
      if (seq !== predictionSeq) return;
      predictionCache.set(sessionId, null);
      if (activeSessionId() === sessionId) prediction.set(null);
    } finally {
      if (predictionPending.get(sessionId) === seq) {
        predictionPending.delete(sessionId);
      }
    }
  };

  const storedRowsToChat = (rows: StoredMessage[]): ChatMessage[] =>
    storedMessagesToChat(rows).map((message) => {
      if (!message.messageId) return message;
      const userId = messageAuthorById.get(message.messageId);
      const authorName = userId ? participantNamesById.get(userId) : undefined;
      return authorName ? { ...message, authorName } : message;
    });

  const mergeStoredRows = (): StoredMessage[] => {
    const seen = new Set<string>();
    const merged: StoredMessage[] = [];
    for (const row of [...olderMessageRows, ...latestMessageRows]) {
      if (seen.has(row.id)) continue;
      seen.add(row.id);
      merged.push(row);
    }
    return merged;
  };

  const loadPlanGoals = async (sessionId = activeSessionId()): Promise<void> => {
    if (!sessionId) {
      plans.set([]);
      goals.set([]);
      if (goalPollTimer !== null) {
        clearTimeout(goalPollTimer);
        goalPollTimer = null;
      }
      return;
    }
    try {
      const [planRows, goalRows] = await Promise.all([
        listPlans(sessionId).catch(() => [] as Plan[]),
        listGoals(sessionId).catch(() => [] as Goal[]),
      ]);
      if (activeSessionId() !== sessionId) return;
      plans.set(planRows);
      goals.set(goalRows);
      if (goalPollTimer !== null) {
        clearTimeout(goalPollTimer);
        goalPollTimer = null;
      }
      if (
        goalRows.some((goal) => goal.status === "active" || Boolean(goal.active_run_id))
      ) {
        goalPollTimer = setTimeout(() => {
          goalPollTimer = null;
          if (activeSessionId() === sessionId) void loadPlanGoals(sessionId);
        }, 2500);
      }
    } catch (error) {
      console.warn("load plan/goal state failed:", describeError(error));
    }
  };

  const activeGoal = (): Goal | null =>
    goals().find((goal) =>
      ["proposed", "active", "paused", "waiting_user", "awaiting_completion"].includes(
        goal.status,
      ),
    ) ?? null;

  const loadSessionMessages = async (
    sessionId: string | null,
    force = false,
  ): Promise<void> => {
    if (!sessionId) {
      clearMessages();
      return;
    }
    if (!force && loadedSessionId === sessionId) return;
    if (loadedSessionId !== sessionId) sessionReadCursors.set([]);
    const seq = ++messagesSeq;
    const readSeq = ++readCursorsSeq;
    const groupChat = isGroupChatSession(sessionId);
    try {
      const rows = await listMessages(sessionId, 200);
      const [participants, authors, reads] = await Promise.all([
        listSessionParticipants(sessionId).catch(() => [] as SessionParticipant[]),
        listMessageAuthors(sessionId).catch(() => [] as MessageAuthor[]),
        groupChat
          ? listSessionReads(sessionId).catch(() => null)
          : Promise.resolve(null),
      ]);
      if (seq !== messagesSeq || activeSessionId() !== sessionId) return;
      if (running() && !force) return;
      participantNamesById = new Map(
        participants.map((participant) => [
          participant.user_id,
          participant.display_name,
        ]),
      );
      messageAuthorById = new Map(
        authors.map((author) => [author.message_id, author.user_id]),
      );
      latestMessageRows = rows;
      if (olderMessageRows.length === 0 && !olderMessagesExhausted) {
        messageCursor = rows[0]?.id ?? null;
        messageHasMore.set(rows.length >= 200);
      }
      messages.set(storedRowsToChat(mergeStoredRows()));
      sessionParticipants.set(participants);
      if (groupChat) {
        if (reads !== null && readSeq === readCursorsSeq) {
          sessionReadCursors.set(reads);
        }
      } else {
        sessionReadCursors.set([]);
      }
      loadedSessionId = sessionId;
      void refreshSessionTurns(sessionId, seq);
      void loadPlanGoals(sessionId);
      void refreshPrediction(sessionId);
      void loadMessageFeedback(sessionId);
      if (groupChat) {
        const latestMessageId = rows[rows.length - 1]?.id;
        if (latestMessageId) {
          markGroupMessageRead(sessionId, latestMessageId, readSeq);
        }
        scheduleGroupPoll(sessionId);
      }
      const lastRun = [...rows]
        .reverse()
        .find((message) => message.role === "assistant" && message.run_id)?.run_id;
      if (lastRun) void refreshRunTree(lastRun);
    } catch (error) {
      if (seq === messagesSeq) loadedSessionId = null;
      console.warn("load messages failed:", describeError(error));
    }
  };

  const refreshSessionTurns = async (
    sessionId: string,
    seq: number,
  ): Promise<boolean> => {
    try {
      const page = await listSessionTurns(sessionId, { limit: 100 });
      if (seq !== messagesSeq || activeSessionId() !== sessionId) return false;
      sessionTurns.set(page.turns);
      sessionTurnTotal.set(page.total);
      sessionTurnsHasMore.set(
        page.turns.length > 0 && page.turns[0].number > 1,
      );
      return true;
    } catch (error) {
      console.warn("load session turns failed:", describeError(error));
      return false;
    }
  };

  const loadOlderSessionTurns = async (): Promise<boolean> => {
    const sessionId = activeSessionId();
    const before = sessionTurns()[0]?.message_id;
    if (!sessionId || !before || sessionTurnsLoading()) return false;
    const seq = messagesSeq;
    sessionTurnsLoading.set(true);
    try {
      const page = await listSessionTurns(sessionId, { limit: 100, before });
      if (seq !== messagesSeq || activeSessionId() !== sessionId) return false;
      sessionTurns.update((turns) => [...page.turns, ...turns]);
      sessionTurnTotal.set(page.total);
      sessionTurnsHasMore.set(
        page.turns.length > 0 && page.turns[0].number > 1,
      );
      return true;
    } catch (error) {
      if (seq === messagesSeq) errorText.set(describeError(error));
      return false;
    } finally {
      if (seq === messagesSeq) sessionTurnsLoading.set(false);
    }
  };

  const loadOlderMessagePage = async (): Promise<MessageLoadOutcome> => {
    if (messagePageLoad) return messagePageLoad;
    const sessionId = activeSessionId();
    const before = messageCursor;
    if (!sessionId || !before || olderMessagesExhausted) return "exhausted";
    const seq = messagesSeq;
    const task = (async (): Promise<MessageLoadOutcome> => {
      messageLoadingMore.set(true);
      try {
        const rows = await listMessages(sessionId, 200, { before });
        if (seq !== messagesSeq || activeSessionId() !== sessionId) {
          return "cancelled";
        }
        const known = new Set(olderMessageRows.map((row) => row.id));
        const additions = rows.filter((row) => !known.has(row.id));
        olderMessageRows = [...additions, ...olderMessageRows];
        if (additions.length > 0) {
          messageCursor = additions[0]?.id ?? null;
          messages.update((list) => [...storedRowsToChat(additions), ...list]);
        } else {
          messageCursor = null;
        }
        olderMessagesExhausted = rows.length < 200 || additions.length === 0;
        messageHasMore.set(!olderMessagesExhausted);
        return olderMessagesExhausted ? "exhausted" : "loaded";
      } catch (error) {
        if (seq === messagesSeq) errorText.set(describeError(error));
        return "failed";
      } finally {
        if (seq === messagesSeq) messageLoadingMore.set(false);
      }
    })();
    messagePageLoad = task;
    try {
      return await task;
    } finally {
      if (messagePageLoad === task) messagePageLoad = null;
    }
  };

  const loadOlderMessages = async (): Promise<void> => {
    await loadOlderMessagePage();
  };

  const loadMessagesThrough = async (messageId: string): Promise<boolean> => {
    const sessionId = activeSessionId();
    if (!sessionId) return false;
    while (activeSessionId() === sessionId) {
      if (
        messages().some(
          (message) => message.messageId === messageId || message.id === messageId,
        )
      ) {
        return true;
      }
      if (!messageHasMore()) return false;
      const outcome = await loadOlderMessagePage();
      if (outcome === "failed" || outcome === "cancelled") return false;
    }
    return false;
  };

  const loadAllOlderMessages = async (): Promise<boolean> => {
    const sessionId = activeSessionId();
    if (!sessionId) return false;
    while (activeSessionId() === sessionId && messageHasMore()) {
      const outcome = await loadOlderMessagePage();
      if (outcome === "failed" || outcome === "cancelled") return false;
    }
    return activeSessionId() === sessionId;
  };

  const activeRootId = (): string | null => branchRootId() ?? activeSessionId();

  const branchPosition = (): number => {
    const id = activeSessionId();
    const index = branchFamily().findIndex((member) => member.id === id);
    return index >= 0 ? index : 0;
  };

  const refreshBranchFamily = async (
    sessionId: string,
  ): Promise<SessionFamilyMember[]> => {
    const seq = ++branchSeq;
    try {
      const family = await getSessionFamily(sessionId);
      if (seq !== branchSeq) return family;
      const current = activeSessionId();
      if (current !== sessionId && !family.some((member) => member.id === current)) {
        return family;
      }
      branchFamily.set(family);
      branchRootId.set(family[0]?.id ?? sessionId);
      return family;
    } catch {
      if (seq === branchSeq) {
        branchRootId.set(branchRootId() ?? sessionId);
      }
      return [];
    }
  };

  const openSession = async (id: string, preferLatestBranch = false): Promise<void> => {
    clearMessages();
    activeSessionId.set(id);
    branchRootId.set(id);
    branchFamily.set([]);
    await loadSessionMessages(id, true);
    const family = await refreshBranchFamily(id);
    if (!preferLatestBranch || family.length <= 1 || running()) return;
    const latest = family[family.length - 1];
    if (latest.id !== id) {
      activeSessionId.set(latest.id);
      clearMessages();
      await loadSessionMessages(latest.id, true);
    }
  };

  const switchBranch = (delta: number): void => {
    const family = branchFamily();
    if (family.length <= 1) return;
    if (running()) stop();
    const index = branchPosition();
    const next = family[(index + delta + family.length) % family.length];
    if (!next || next.id === activeSessionId()) return;
    activeSessionId.set(next.id);
    clearMessages();
    errorText.set(null);
    statusText.set(null);
    void loadSessionMessages(next.id, true);
  };

  const loadExport = async (format: "markdown" | "json"): Promise<void> => {
    const sessionId = activeSessionId();
    if (!sessionId) return;
    exportFormat.set(format);
    exportBusy.set(true);
    exportMessage.set(null);
    try {
      exportText.set(await exportSession(sessionId, format));
    } catch (error) {
      exportMessage.set(describeError(error));
    } finally {
      exportBusy.set(false);
    }
  };

  const openExport = (): void => {
    exportOpen.set(true);
    exportText.set("");
    exportMessage.set(null);
    void loadExport("markdown");
  };

  const copyExport = async (): Promise<void> => {
    if (!exportText()) return;
    try {
      const result = await Clipboard.writeText(exportText());
      exportMessage.set(result === "failed" ? "复制失败" : "已复制");
    } catch (error) {
      exportMessage.set(describeError(error));
    }
  };

  const exportPreview = (): string => {
    const text = exportText();
    return exportFormat() === "json" ? `\`\`\`json\n${text}\n\`\`\`` : text;
  };

  const decideRunApproval = async (
    approvalId: string,
    decision: "approved" | "denied",
  ): Promise<void> => {
    try {
      await decideApproval(approvalId, decision);
      const runId = currentRunId();
      if (runId) await refreshApprovals(runId);
    } catch (error) {
      errorText.set(describeError(error));
    }
  };

  const stopSpeaking = (muteRun = false): void => {
    if (muteRun) speechMutedForRun = true;
    speechStream?.dispose();
    speechStream = null;
    speechPlayer?.stop();
    speaking.set(false);
  };

  const beginSpeechStream = (): void => {
    speechStream?.dispose();
    let stream: SpeechStream;
    stream = new SpeechStream({
      sessionId: activeSessionId(),
      voice: speechVoice(),
      onStart: () => {
        if (!voiceOpen() || !voiceAutoSpeak() || speechMutedForRun) {
          stream.stop();
          speaking.set(false);
          return;
        }
        speaking.set(true);
        voiceStatus.set(voiceContinuous() ? "正在回复（可随时打断）" : "正在朗读回复…");
      },
      onEnd: () => {
        if (speechStream === stream) speechStream = null;
        speaking.set(false);
        if (!voiceOpen()) return;
        if (voiceContinuous()) {
          voiceStatus.set("正在聆听（可随时打断）");
          if (!voiceListening()) startVoiceListening();
        } else {
          voiceStatus.set("朗读完成");
        }
      },
      onError: (message) => {
        if (speechStream === stream) speechStream = null;
        speaking.set(false);
        if (!voiceOpen()) return;
        voiceStatus.set(message);
        if (voiceContinuous() && !voiceListening()) startVoiceListening();
      },
    });
    speechStream = stream;
  };

  const speakText = async (text: string): Promise<void> => {
    const spoken = speakableText(text);
    if (!spoken) return;
    cancelInlineDictation(false);
    const canPlay = await AudioPlayer.available().catch(() => false);
    if (!canPlay) {
      voiceStatus.set("当前平台无法播放语音");
      return;
    }
    stopSpeaking(false);
    speaking.set(true);
    voiceStatus.set("正在朗读…");
    try {
      if (!speechPlayer) speechPlayer = new SpeechPlayer();
      await speechPlayer.speak(spoken, {
        sessionId: activeSessionId(),
        voice: speechVoice(),
        onStart: () => speaking.set(true),
        onEnd: () => {
          if (!speaking()) return;
          speaking.set(false);
          if (voiceOpen()) voiceStatus.set("朗读完成");
        },
        onError: (message) => {
          speaking.set(false);
          voiceStatus.set(message);
        },
      });
    } catch (error) {
      speaking.set(false);
      voiceStatus.set(describeError(error));
    }
  };

  const speakMessage = (message: ChatMessage): void => {
    if (!message.text.trim()) return;
    void speakText(message.text);
  };

  const closeVoice = (): void => {
    dictation?.dispose();
    dictation = null;
    voiceListening.set(false);
    stopSpeaking(true);
    voiceOpen.set(false);
    voiceStatus.set(null);
    voiceError.set(null);
  };

  const openVoice = async (): Promise<void> => {
    cancelInlineDictation(false);
    composerDictationError.set(null);
    voiceOpen.set(true);
    voiceError.set(null);
    voiceStatus.set(null);
    const available = await speechAvailable();
    voiceAvailable.set(available);
    if (!available) voiceStatus.set("当前平台不支持语音识别，仍可朗读回复");
  };

  const toggleVoice = (): void => {
    if (voiceOpen()) closeVoice();
    else void openVoice();
  };

  const interruptVoiceTurn = (): void => {
    if (dictationBargeIn) return;
    dictationBargeIn = true;
    if (speaking() || speechStream) stopSpeaking(true);
    if (running()) stop();
    if (voiceOpen()) voiceStatus.set("已打断，继续聆听…");
  };

  const startVoiceListening = (): void => {
    if (voiceListening()) return;
    cancelInlineDictation(false);
    dictationBargeIn = false;
    voiceError.set(null);
    voiceTranscript.set("");
    voiceStatus.set(
      voiceContinuous() && (running() || speaking())
        ? "正在聆听（可随时打断）"
        : "正在聆听…",
    );
    dictation?.dispose();
    voiceListening.set(true);
    dictation = startDictation(
      {
        onStart: () => {
          voiceListening.set(true);
          voiceStatus.set(
            voiceContinuous() && (running() || speaking())
              ? "正在聆听（可随时打断）"
              : "正在聆听…",
          );
        },
        onTranscript: (text) => {
          voiceTranscript.set(text);
          if (
            voiceContinuous() &&
            text.trim() &&
            (speaking() || running()) &&
            !dictationBargeIn
          ) {
            interruptVoiceTurn();
          }
        },
        onEnd: (text, error) => {
          voiceListening.set(false);
          dictation = null;
          const finalText = (text || voiceTranscript()).trim();
          if (error) {
            voiceError.set(error);
            voiceStatus.set(null);
            return;
          }
          if (!finalText) {
            voiceStatus.set("没有听到说话内容");
            return;
          }
          if (voiceContinuous() && (speaking() || running()) && !dictationBargeIn) {
            interruptVoiceTurn();
          }
          voiceTranscript.set(finalText);
          updateDraft(finalText);
          if (!voiceContinuous() && running()) {
            voiceStatus.set("回复生成中，可稍后发送");
            return;
          }
          voiceStatus.set("已识别，正在发送…");
          const sending = send("chat").then(() => {
            if (running()) voiceStatus.set("正在生成回复…");
          });
          if (voiceContinuous()) startVoiceListening();
          void sending;
        },
      },
      speechLocale(speechLanguage()),
    );
  };

  const stopVoiceListening = (): void => {
    voiceContinuous.set(false);
    dictation?.stop();
  };

  const sendVoiceTranscript = (): void => {
    const text = voiceTranscript().trim();
    if (!text || running()) return;
    updateDraft(text);
    voiceStatus.set("正在发送…");
    void send("chat").then(() => {
      if (running()) voiceStatus.set("正在生成回复…");
      if (voiceContinuous() && voiceOpen() && !voiceListening()) startVoiceListening();
    });
  };

  const toggleVoiceContinuous = (): void => {
    const next = !voiceContinuous();
    voiceContinuous.set(next);
    if (next && voiceAvailable() && voiceOpen() && !voiceListening()) {
      startVoiceListening();
    }
  };

  const toggleVoiceAutoSpeak = (): void => {
    const next = !voiceAutoSpeak();
    voiceAutoSpeak.set(next);
    if (!next) {
      speechStream?.dispose();
      speechStream = null;
      speechPlayer?.stop();
      speaking.set(false);
    }
  };

  const openPromptLibrary = (): void => {
    promptOpen.set(true);
    promptMessage.set(null);
    promptTitle.set("");
    void loadPrompts();
  };

  const closePromptLibrary = (): void => {
    promptOpen.set(false);
    promptMessage.set(null);
  };

  const saveDraftAsPrompt = async (): Promise<void> => {
    const body = draft().trim();
    if (!body) {
      promptMessage.set("输入框内容为空，无法保存为提示词");
      return;
    }
    const title = promptTitle().trim() || body.split("\n")[0].slice(0, 40);
    promptBusy.set(true);
    promptMessage.set(null);
    try {
      const created = await createPrompt({ title, body });
      prompts.update((list) => [created, ...list.filter((item) => item.id !== created.id)]);
      promptTitle.set("");
      promptMessage.set("提示词已保存");
    } catch (error) {
      promptMessage.set(describeError(error));
    } finally {
      promptBusy.set(false);
    }
  };

  const usePrompt = (prompt: PromptTemplate): void => {
    updateDraft(prompt.body);
    promptOpen.set(false);
    promptMessage.set(null);
  };

  const acceptPrediction = (): void => {
    const suggestion = prediction();
    if (!suggestion || running() || draft().trim().length > 0) return;
    updateDraft(suggestion);
    prediction.set(null);
  };

  const removePrompt = async (id: string): Promise<void> => {
    try {
      await deletePrompt(id);
      prompts.update((list) => list.filter((item) => item.id !== id));
      promptMessage.set("提示词已删除");
    } catch (error) {
      promptMessage.set(describeError(error));
    }
  };

  const handleEvent = (event: RunEvent): void => {
    statusText.set(null);
    switch (event.type) {
      case "message.delta":
        if (typeof event.text === "string") {
          deltaBuffer?.push(event.text);
          if (voiceOpen() && voiceAutoSpeak() && !speechMutedForRun) {
            speechStream?.push(event.text);
          }
        }
        break;
      case "context.compacted": {
        const dropped = event.droppedMessages ?? 0;
        const estimated = event.estimatedInputTokens ?? 0;
        const available = event.availableInputTokens ?? 0;
        contextNotice.set(
          `上下文已压缩：省略 ${dropped} 条较早消息（估算 ${estimated} / ${available} tokens）`,
        );
        break;
      }
      case "run.completed": {
        deltaBuffer?.flush();
        deltaBuffer = null;
        const finishedId = activeAssistantId;
        const reply = finishedId
          ? (messages().find((message) => message.id === finishedId)?.text ?? "")
          : "";
        finishStreaming();
        activeAssistantId = null;
        running.set(false);
        currentRunId.set(null);
        approvals.set([]);
        void refreshUsage();
        if (event.runId) void refreshRunTree(event.runId);
        void loadSessions();
        const completedSessionId = activeSessionId();
        if (completedSessionId) {
          void loadPlanGoals(completedSessionId);
          predictionCache.delete(completedSessionId);
          predictionPending.delete(completedSessionId);
        }
        predictionSeq += 1;
        prediction.set(null);
        void loadSessionMessages(completedSessionId, true).finally(() => {
          if (activeSessionId() === completedSessionId && !running()) {
            void dispatchQueuedMessage();
          }
        });
        if (voiceOpen() && voiceAutoSpeak() && !speechMutedForRun) {
          if (speechStream) {
            voiceStatus.set(
              voiceContinuous() ? "正在回复（可随时打断）" : "正在朗读回复…",
            );
            speechStream.finish(reply);
          } else if (reply.trim()) {
            voiceStatus.set("正在朗读回复…");
            void speakText(reply);
          }
        } else {
          speechStream?.dispose();
          speechStream = null;
        }
        if (voiceOpen() && voiceContinuous() && !voiceListening()) startVoiceListening();
        break;
      }
      case "run.error":
        deltaBuffer?.flush();
        deltaBuffer = null;
        finishStreaming();
        activeAssistantId = null;
        running.set(false);
        currentRunId.set(null);
        approvals.set([]);
        errorText.set(event.message ?? event.code ?? "运行失败");
        speechStream?.dispose();
        speechStream = null;
        speaking.set(false);
        if (voiceOpen()) {
          voiceStatus.set("回复生成失败");
          if (voiceContinuous() && !voiceListening()) startVoiceListening();
        }
        const failedSessionId = activeSessionId();
        predictionSeq += 1;
        prediction.set(null);
        void loadSessionMessages(failedSessionId, true).finally(() => {
          if (activeSessionId() === failedSessionId && !running()) {
            void dispatchQueuedMessage();
          }
        });
        break;
      case "reasoning.delta":
        if (typeof event.text === "string" && event.text.length > 0) {
          const id = `reasoning-${event.messageId ?? currentRunId() ?? "live"}`;
          if (messages().some((message) => message.id === id)) {
            updateMessage(id, (message) => ({
              ...message,
              detail: `${message.detail ?? ""}${event.text}`,
              toolInput: `${message.toolInput ?? ""}${event.text}`,
            }));
          } else {
            appendMessage({
              id,
              role: "tool",
              text: "",
              streaming: false,
              title: "reasoning",
              detail: event.text,
              toolName: "reasoning",
              toolSummary: "思考过程",
              toolInput: event.text,
              toolStatus: "running",
              collapsed: true,
            });
          }
        }
        break;
      case "tool.call":
        {
          const callId = event.id ?? localId("call");
          const name = event.name ?? "tool";
        appendMessage({
          id: `tool-call-${callId}`,
          role: "tool",
          text: "",
          streaming: false,
          title: `tool.call ${name}${event.id ? ` · ${event.id}` : ""}`,
          detail: formatDetail(event.args),
          toolCallId: callId,
          toolName: name,
          toolSummary: toolSummaryFromArgs(name, event.args),
          toolInput: formatDetail(event.args),
          toolStatus: "running",
          collapsed: true,
        });
        }
        {
          const runId = event.runId ?? currentRunId();
          if (runId) void refreshApprovals(runId);
        }
        break;
      case "tool.result":
        {
          const callId = event.id ?? localId("result");
          const existing = messages().find(
            (message) =>
              message.role === "tool" &&
              message.toolCallId === callId,
          );
          if (existing) {
            const fields = toolResultFields(
              existing.toolName,
              event.content ?? "",
              Boolean(event.isError),
            );
            updateMessage(existing.id, (message) => ({
              ...message,
              detail: fields.detail,
              toolOutput: fields.detail,
              toolError: Boolean(event.isError),
              toolStatus: event.isError ? "error" : "success",
              app: fields.app,
              ...(fields.sources ? { sources: fields.sources } : {}),
            }));
          } else {
            const fields = toolResultFields(
              undefined,
              event.content ?? "",
              Boolean(event.isError),
            );
            appendMessage({
              id: `tool-result-${callId}`,
              role: "tool",
              text: "",
              streaming: false,
              title: `tool.result${event.id ? ` · ${event.id}` : ""}${event.isError ? " · 失败" : ""}`,
              detail: fields.detail,
              toolCallId: callId,
              toolSummary: event.id ?? "工具结果",
              toolOutput: fields.detail,
              toolError: Boolean(event.isError),
              toolStatus: event.isError ? "error" : "success",
              app: fields.app,
              sources: fields.sources,
              collapsed: true,
            });
          }
        }
        break;
      case "subrun.started": {
        const child = String(event.subrunRunId ?? event.run_id ?? event.runId ?? localId("subrun"));
        appendMessage({
          id: `subrun-${child}`,
          role: "tool",
          text: "",
          streaming: false,
          title: `subrun.started · ${child}`,
          detail: "子 run 已排队",
          collapsed: true,
        });
        const parent = event.runId ?? currentRunId();
        if (parent) void refreshRunTree(parent);
        break;
      }
      case "subrun.finished": {
        const child = String(event.subrunRunId ?? event.run_id ?? event.runId ?? localId("subrun"));
        const status = typeof event.status === "string" ? event.status : "finished";
        const id = `subrun-${child}`;
        if (messages().some((message) => message.id === id)) {
          updateMessage(id, (message) => ({
            ...message,
            title: `subrun.finished · ${child} · ${status}`,
            detail: `最终状态：${status}`,
          }));
        } else {
          appendMessage({
            id,
            role: "tool",
            text: "",
            streaming: false,
            title: `subrun.finished · ${child} · ${status}`,
            detail: `最终状态：${status}`,
            collapsed: true,
          });
        }
        const parent = event.runId ?? currentRunId();
        if (parent) void refreshRunTree(parent);
        break;
      }
      default:
        break;
    }
  };

  const stop = (): void => {
    const runId = currentRunId();
    sendGeneration += 1;
    speechMutedForRun = true;
    speechStream?.dispose();
    speechStream = null;
    speechPlayer?.stop();
    speaking.set(false);
    deltaBuffer?.flush();
    deltaBuffer = null;
    finishStreaming();
    subscription?.close();
    subscription = null;
    activeAssistantId = null;
    running.set(false);
    currentRunId.set(null);
    approvals.set([]);
    statusText.set(null);
    if (runId) {
      cancelRun(runId).catch((error) => console.warn("cancelRun failed:", describeError(error)));
    }
  };

  const startRun = (runId: string, assistantId: string, token: string): void => {
    speechMutedForRun = false;
    speechPlayer?.stop();
    speaking.set(false);
    if (voiceOpen() && voiceAutoSpeak()) {
      beginSpeechStream();
    } else {
      speechStream?.dispose();
      speechStream = null;
    }
    deltaBuffer = new DeltaBuffer((chunk) => {
      updateMessage(assistantId, (message) => ({ ...message, text: message.text + chunk }));
    });
    const sub = subscribeRun({
      runId,
      fromSeq: 0,
      token,
      spaceId: activeSpace(),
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

  const sendNow = async (
    mode: ChatSendMode,
    rawText: string,
    attachments: ChatAttachment[],
    snapshot?: Pick<
      QueuedMessage,
      | "model"
      | "agentId"
      | "reasoningEffort"
      | "permissionMode"
      | "mcpAccounts"
      | "knowledgeCollectionIds"
    >,
  ): Promise<DispatchResult> => {
    const text = rawText.trim();
    if ((!text && attachments.length === 0) || running()) return "cancelled";
    const generation = ++sendGeneration;
    const model = snapshot ? snapshot.model : selectedModel();
    const agentId = snapshot ? snapshot.agentId : selectedAgentId();
    const reasoning = snapshot
      ? snapshot.reasoningEffort
      : selectedReasoningEffort();
    const permission = snapshot
      ? snapshot.permissionMode
      : permissionMode();
    const mcpAccounts = snapshot
      ? snapshot.mcpAccounts
      : selectedMcpAccountOverrides();
    const knowledgeCollectionIds = snapshot
      ? snapshot.knowledgeCollectionIds
      : selectedKnowledgeCollectionIds();
    const groupChat = isGroupChatSession(activeSessionId());
    stopSpeaking(true);
    errorText.set(null);
    statusText.set(null);
    contextNotice.set(null);
    approvals.set([]);
    if (!groupChat) running.set(true);
    try {
      const token = await readToken();
      if (!token) throw new Error("未登录：未找到访问令牌");
      let sessionId = activeSessionId();
      if (!sessionId) {
        const title = text || attachments[0]?.name || "附件对话";
        const created = await createSession(title.slice(0, 40), {
          projectId: activeProjectId(),
        });
        sessions.update((list) => sortSessions([created, ...list]));
        sessionId = created.id;
        activeSessionId.set(created.id);
        branchRootId.set(created.id);
        branchFamily.set([]);
        loadedSessionId = created.id;
        migratePendingQueue(created.id);
      } else if (loadedSessionId !== sessionId) {
        await loadSessionMessages(sessionId, true);
      }
      predictionCache.delete(sessionId);
      predictionPending.delete(sessionId);
      predictionSeq += 1;
      prediction.set(null);
      const optimisticId = localId("user");
      appendMessage({
        id: optimisticId,
        role: "user",
        text,
        streaming: false,
        attachments,
      });
      const inputText =
        mode === "image"
          ? `Use the generate_image tool to create: ${text}`
          : mode === "edit"
            ? `Use the edit_image tool to edit the latest image in this conversation: ${text}`
          : mode === "video"
            ? `Use the generate_video tool to create: ${text}`
            : text;
      const runOptions = {
        model,
        attachments: attachments.map(toRunAttachment),
        agentId,
        reasoningEffort: reasoning,
        permissionMode: permission,
        mcpAccounts,
        knowledgeCollectionIds,
        maxSteps: maxToolSteps(),
        workspaceRoot: activeLocalProjectPath(),
        mode:
          mode === "search" ||
          mode === "study" ||
          mode === "code" ||
          mode === "shopping" ||
          mode === "plan" ||
          mode === "goal"
            ? mode
            : undefined,
        goalId:
          mode === "goal"
            ? goals().find((goal) =>
                ["active", "paused", "waiting_user"].includes(goal.status),
              )?.id
            : undefined,
      };
      let run: Run | null = null;
      if (groupChat) {
        const result = await sendSessionMessage(sessionId, inputText, runOptions);
        if (generation !== sendGeneration) {
          if (result.run) {
            cancelRun(result.run.id).catch((error) =>
              console.warn("cancelRun failed:", describeError(error)),
            );
          }
          return "cancelled";
        }
        if (result.message) {
          const persisted = storedMessagesToChat([result.message]).find(
            (message) => message.role === "user",
          );
          if (persisted) {
            const authorName =
              (activeAccountId()
                ? participantNamesById.get(activeAccountId() ?? "")
                : undefined) ?? displayName();
            messages.update((list) =>
              list.map((message) =>
                message.id === optimisticId
                  ? { ...persisted, authorName: authorName || undefined }
                  : message,
              ),
            );
            if (activeAccountId()) {
              messageAuthorById.set(result.message.id, activeAccountId() ?? "");
            }
          }
        }
        run = result.run;
        if (!run) {
          if (result.message?.id) {
            markGroupMessageRead(sessionId, result.message.id);
          }
          return "started";
        }
        running.set(true);
      } else {
        run = await createRun(sessionId, inputText, runOptions);
      }
      if (generation !== sendGeneration || !running() || !run) {
        if (run) {
          cancelRun(run.id).catch((error) =>
            console.warn("cancelRun failed:", describeError(error)),
          );
        }
        return "cancelled";
      }
      const assistantId = localId("assistant");
      activeAssistantId = assistantId;
      appendMessage({ id: assistantId, role: "assistant", text: "", streaming: true });
      currentRunId.set(run.id);
      startRun(run.id, assistantId, token);
      return "started";
    } catch (error) {
      if (generation !== sendGeneration) return "cancelled";
      running.set(false);
      currentRunId.set(null);
      activeAssistantId = null;
      errorText.set(describeError(error));
      return "failed";
    }
  };

  const send = async (mode: ChatSendMode = "chat"): Promise<void> => {
    commitInlineDictationForAction();
    const text = draft().trim();
    const attachments = pendingAttachments();
    if (!text && attachments.length === 0) return;
    if (running()) {
      if (!enqueueMessage(mode, text, attachments)) return;
      updateDraft("", true, true);
      pendingAttachments.set([]);
      return;
    }
    updateDraft("", true, true);
    pendingAttachments.set([]);
    const result = await sendNow(mode, text, attachments);
    if (result === "failed" && draft().trim().length === 0) {
      updateDraft(text, true, true);
      if (attachments.length > 0) pendingAttachments.set(attachments);
    }
  };

  const dispatchQueuedMessage = async (): Promise<void> => {
    const sessionId = activeSessionId();
    if (!sessionId || running()) return;
    const queued = sessionMessageQueues.get(sessionId);
    if (!queued?.length) return;
    const [next, ...remaining] = queued;
    if (remaining.length > 0) sessionMessageQueues.set(sessionId, remaining);
    else sessionMessageQueues.delete(sessionId);
    syncQueuedMessages();
    const result = await sendNow(next.mode, next.text, next.attachments, next);
    if (result === "failed") {
      sessionMessageQueues.set(sessionId, [
        next,
        ...(sessionMessageQueues.get(sessionId) ?? []),
      ]);
      syncQueuedMessages();
    }
  };

  const branchAndRun = async (
    beforeMessageId: string,
    text: string,
    attachments: ChatAttachment[] = [],
  ): Promise<boolean> => {
    const sessionId = activeSessionId();
    const trimmed = text.trim();
    if (!sessionId || !beforeMessageId || running()) return false;
    errorText.set(null);
    statusText.set(null);
    contextNotice.set(null);
    approvals.set([]);
    running.set(true);
    try {
      const token = await readToken();
      if (!token) throw new Error("未登录：未找到访问令牌");
      const branch = await createBranch(sessionId, beforeMessageId, trimmed, {
        model: selectedModel(),
        attachments: attachments.map(toRunAttachment),
        agentId: selectedAgentId(),
        reasoningEffort: selectedReasoningEffort(),
        permissionMode: permissionMode(),
        mcpAccounts: selectedMcpAccountOverrides(),
        knowledgeCollectionIds: selectedKnowledgeCollectionIds(),
        maxSteps: maxToolSteps(),
        workspaceRoot: activeLocalProjectPath(),
      });
      branchRootId.set(branchRootId() ?? sessionId);
      activeSessionId.set(branch.session.id);
      loadedSessionId = null;
      clearMessages();
      await loadSessionMessages(branch.session.id, true);
      void refreshBranchFamily(branch.session.id);
      const assistantId = localId("assistant");
      activeAssistantId = assistantId;
      appendMessage({ id: assistantId, role: "assistant", text: "", streaming: true });
      currentRunId.set(branch.run.id);
      startRun(branch.run.id, assistantId, token);
      return true;
    } catch (error) {
      running.set(false);
      currentRunId.set(null);
      activeAssistantId = null;
      errorText.set(describeError(error));
      return false;
    }
  };

  const saveEditedMessage = async (): Promise<void> => {
    const message = editMessage();
    const text = editDraft().trim();
    if (!message?.messageId || !text) return;
    editBusy.set(true);
    const ok = await branchAndRun(message.messageId, text);
    editBusy.set(false);
    if (ok) editMessage.set(null);
  };

  const regenerateMessage = (message: ChatMessage): void => {
    const list = messages();
    const index = list.findIndex((item) => item.id === message.id);
    if (index < 0) return;
    const user = [...list.slice(0, index)]
      .reverse()
      .find((item) => item.role === "user" && item.messageId);
    if (!user?.messageId) return;
    void branchAndRun(user.messageId, user.text, user.attachments ?? []);
  };

  const copyMessage = async (message: ChatMessage): Promise<void> => {
    if (!message.text) return;
    try {
      const result = await Clipboard.writeText(message.text);
      statusText.set(result === "failed" ? "复制失败" : "消息已复制");
    } catch (error) {
      errorText.set(describeError(error));
    }
  };

  const toggleMessageFeedback = async (
    message: ChatMessage,
    rating: FeedbackRating,
  ): Promise<void> => {
    const messageId = message.messageId;
    if (!messageId) return;
    const previous = feedback()[messageId];
    const next = previous === rating ? null : rating;
    const optimistic = { ...feedback() };
    if (next) optimistic[messageId] = next;
    else delete optimistic[messageId];
    feedback.set(optimistic);
    try {
      await setMessageFeedback(messageId, next);
    } catch (error) {
      const reverted = { ...feedback() };
      if (previous) reverted[messageId] = previous;
      else delete reverted[messageId];
      feedback.set(reverted);
      errorText.set(describeError(error));
    }
  };

  const pickTextFiles = async (): Promise<void> => {
    errorText.set(null);
    try {
      const picked = await Picker.pickFiles({
        multiple: true,
        limit: 5,
        maxSize: 8 * 1024 * 1024,
        filters: [
          {
            name: "Documents",
            extensions: [
              "txt", "md", "json", "csv", "yaml", "yml", "toml", "xml",
              "rs", "ts", "tsx", "js", "py", "html", "css", "sql",
              "pdf", "docx", "pptx", "xlsx", "htm",
            ],
          },
        ],
      });
      const additions: ChatAttachment[] = [];
      for (const item of picked) {
        if (!item.file || item.status === "tooLarge") {
          errorText.set(`文件 ${item.name} 超过 8 MB，未添加`);
          continue;
        }
        const mime = documentMime(item.type || "", item.name);
        if (isDocumentMime(mime, item.name)) {
          additions.push({
            type: "document",
            name: item.name,
            mime,
            dataBase64: await fileToBase64(item.file),
          });
        } else {
          additions.push({
            type: "text",
            name: item.name,
            mime,
            text: await item.file.text(),
          });
        }
      }
      pendingAttachments.update((list) => [...list, ...additions].slice(0, 8));
    } catch (error) {
      errorText.set(describeError(error));
    }
  };

  const pickImages = async (): Promise<void> => {
    errorText.set(null);
    try {
      const picked = await Picker.pickImages({
        multiple: true,
        limit: 4,
        maxDimension: 2048,
        quality: 0.8,
      });
      const additions: ChatAttachment[] = [];
      for (const item of picked) {
        const mime = item.file.type || "image/jpeg";
        additions.push({
          type: "image",
          name: item.file.name || "图片",
          mime,
          url: await fileToDataUrl(item.file, mime),
        });
      }
      pendingAttachments.update((list) => [...list, ...additions].slice(0, 8));
    } catch (error) {
      errorText.set(describeError(error));
    }
  };

  const pickAudio = async (): Promise<void> => {
    errorText.set(null);
    try {
      const picked = await Picker.pickFiles({
        multiple: true,
        limit: 4,
        maxSize: 25 * 1024 * 1024,
        filters: [
          {
            name: "Audio",
            extensions: ["mp3", "wav", "m4a", "ogg", "webm", "flac", "aac"],
          },
        ],
      });
      const additions: ChatAttachment[] = [];
      for (const item of picked) {
        if (!item.file || item.status === "tooLarge") {
          errorText.set(`音频 ${item.name} 超过 25 MB，未添加`);
          continue;
        }
        additions.push({
          type: "audio",
          name: item.name,
          mime: audioMime(item.type || "", item.name),
          dataBase64: await fileToBase64(item.file),
        });
      }
      pendingAttachments.update((list) => [...list, ...additions].slice(0, 8));
    } catch (error) {
      errorText.set(describeError(error));
    }
  };

  const pickVideo = async (): Promise<void> => {
    errorText.set(null);
    try {
      const picked = await Picker.pickFiles({
        multiple: true,
        limit: 2,
        maxSize: 25 * 1024 * 1024,
        filters: [
          {
            name: "Video",
            extensions: ["mp4", "mov", "m4v", "webm", "mkv", "avi", "mpeg", "mpg", "ogv"],
          },
        ],
      });
      const additions: ChatAttachment[] = [];
      for (const item of picked) {
        if (!item.file || item.status === "tooLarge") {
          errorText.set(`视频 ${item.name} 超过 25 MB，未添加`);
          continue;
        }
        additions.push({
          type: "video",
          name: item.name,
          mime: videoMime(item.type || "", item.name),
          dataBase64: await fileToBase64(item.file),
        });
      }
      pendingAttachments.update((list) => [...list, ...additions].slice(0, 8));
    } catch (error) {
      errorText.set(describeError(error));
    }
  };

  const removePendingAttachment = (index: number): void => {
    pendingAttachments.update((list) => list.filter((_, itemIndex) => itemIndex !== index));
  };

  const attachLibraryFile = (file: UserFile): void => {
    const current = pendingAttachments();
    if (
      current.some(
        (attachment) =>
          attachment.type === "file" && attachment.fileId === file.id,
      )
    ) {
      return;
    }
    if (current.length >= 8) {
      errorText.set("最多附加 8 个文件");
      return;
    }
    pendingAttachments.set([
      ...current,
      {
        type: "file" as const,
        fileId: file.id,
        name: file.name,
        mime: file.mime,
      },
    ]);
  };

  const downloadUserFile = async (fileId: string, name: string): Promise<void> => {
    statusText.set(`正在准备下载：${name}`);
    try {
      const ticket = await createUserFileExport(fileId);
      const url = `${apiBaseUrl().replace(/\/+$/, "")}${ticket.path}`;
      const result = await openUrl(url);
      statusText.set(
        result.opened
          ? `已打开下载：${ticket.filename}`
          : `下载失败：无法打开 ${ticket.filename}`,
      );
    } catch (error) {
      statusText.set(`下载失败：${describeError(error)}`);
    }
  };

  const refreshShares = async (sessionId: string): Promise<void> => {
    const seq = ++sharesSeq;
    try {
      const rows = await listSessionShares(sessionId);
      if (seq === sharesSeq && shareOpen()) shares.set(rows);
    } catch (error) {
      if (seq === sharesSeq) shareMessage.set(describeError(error));
    }
  };

  const openShareDialog = (): void => {
    const sessionId = activeSessionId();
    if (!sessionId) return;
    shareOpen.set(true);
    sharesSeq += 1;
    shareMessage.set(null);
    shareUrl.set(null);
    shares.set([]);
    void refreshShares(sessionId);
  };

  const createShareLink = async (): Promise<void> => {
    const sessionId = activeSessionId();
    if (!sessionId) return;
    shareBusy.set(true);
    shareMessage.set(null);
    try {
      const created = await createSessionShare(sessionId);
      shareUrl.set(`${apiBaseUrl().replace(/\/+$/, "")}${created.path}`);
      await refreshShares(sessionId);
    } catch (error) {
      shareMessage.set(describeError(error));
    } finally {
      shareBusy.set(false);
    }
  };

  const copyShareLink = async (): Promise<void> => {
    const url = shareUrl();
    if (!url) return;
    try {
      const result = await Clipboard.writeText(url);
      shareMessage.set(result === "failed" ? "复制失败" : "分享链接已复制");
    } catch (error) {
      shareMessage.set(describeError(error));
    }
  };

  const revokeShare = async (share: SessionShare): Promise<void> => {
    const sessionId = activeSessionId();
    if (!sessionId) return;
    try {
      await revokeSessionShare(share.id);
      shareUrl.set(null);
      shareMessage.set("链接已撤销");
      await refreshShares(sessionId);
    } catch (error) {
      shareMessage.set(describeError(error));
    }
  };

  const refreshProjectShares = async (projectId: string): Promise<void> => {
    const seq = ++projectSharesSeq;
    try {
      const rows = await listProjectShares(projectId);
      if (seq === projectSharesSeq && projectShareTarget()?.id === projectId) {
        projectShares.set(rows);
      }
    } catch (error) {
      if (seq === projectSharesSeq && projectShareTarget()?.id === projectId) {
        projectShareMessage.set(describeError(error));
      }
    }
  };

  const openProjectShareDialog = (project: Project): void => {
    projectShareTarget.set(project);
    projectShareOpen.set(true);
    projectSharesSeq += 1;
    projectShareMessage.set(null);
    projectShareUrl.set(null);
    projectShares.set([]);
    void refreshProjectShares(project.id);
  };

  const closeProjectShareDialog = (): void => {
    projectShareOpen.set(false);
    projectShareTarget.set(null);
    projectSharesSeq += 1;
    projectShares.set([]);
    projectShareUrl.set(null);
    projectShareMessage.set(null);
    projectShareBusy.set(false);
  };

  const createProjectShareLink = async (): Promise<void> => {
    const project = projectShareTarget();
    if (!project) return;
    projectShareBusy.set(true);
    projectShareMessage.set(null);
    try {
      const created = await createProjectShare(project.id);
      projectShareUrl.set(`${apiBaseUrl().replace(/\/+$/, "")}${created.path}`);
      await refreshProjectShares(project.id);
    } catch (error) {
      projectShareMessage.set(describeError(error));
    } finally {
      projectShareBusy.set(false);
    }
  };

  const copyProjectShareLink = async (): Promise<void> => {
    const url = projectShareUrl();
    if (!url) return;
    try {
      const result = await Clipboard.writeText(url);
      projectShareMessage.set(result === "failed" ? "复制失败" : "分享链接已复制");
    } catch (error) {
      projectShareMessage.set(describeError(error));
    }
  };

  const revokeProjectShareLink = async (share: ProjectShare): Promise<void> => {
    const project = projectShareTarget();
    if (!project) return;
    const result = await AlertDialog.show({
      closeOnBackdropPress: true,
      title: "撤销项目分享链接？",
      description: "撤销后，其他用户将无法查看或导入这个项目模板。",
      actions: [
        { id: "cancel", label: "取消", role: "cancel" },
        { id: "revoke", label: "撤销", role: "destructive" },
      ],
    });
    if (result.action !== "revoke") return;
    try {
      await revokeProjectShare(share.id);
      projectShareUrl.set(null);
      projectShareMessage.set("链接已撤销");
      await refreshProjectShares(project.id);
    } catch (error) {
      projectShareMessage.set(describeError(error));
    }
  };

  const refreshProjectMembers = async (project: Project): Promise<void> => {
    projectMembersBusy.set(true);
    try {
      const [allMembers, collaborators] = await Promise.all([
        listMembers(),
        listProjectMembers(project.id),
      ]);
      if (projectMembersTarget()?.id !== project.id) return;
      projectMembers.set(collaborators);
      const included = new Set(collaborators.map((member) => member.user_id));
      projectMemberCandidates.set(
        allMembers.filter((member) => !included.has(member.user_id)),
      );
    } catch (error) {
      projectMembersMessage.set(describeError(error));
    } finally {
      if (projectMembersTarget()?.id === project.id) {
        projectMembersBusy.set(false);
      }
    }
  };

  const openProjectMembers = (project: Project): void => {
    projectMembersTarget.set(project);
    projectMembersOpen.set(true);
    projectMembers.set([]);
    projectMemberCandidates.set([]);
    projectMemberRole.set("editor");
    projectMembersMessage.set(null);
    void refreshProjectMembers(project);
  };

  const closeProjectMembers = (): void => {
    projectMembersOpen.set(false);
    projectMembersTarget.set(null);
    projectMembers.set([]);
    projectMemberCandidates.set([]);
    projectMembersMessage.set(null);
    projectMembersBusy.set(false);
  };

  const addProjectMember = async (member: Member): Promise<void> => {
    const project = projectMembersTarget();
    if (!project) return;
    projectMembersMessage.set(null);
    try {
      await setProjectMember(project.id, member.user_id, projectMemberRole());
      await refreshProjectMembers(project);
    } catch (error) {
      projectMembersMessage.set(describeError(error));
    }
  };

  const changeProjectMemberRole = async (
    member: ProjectMember,
    role: "editor" | "viewer",
  ): Promise<void> => {
    const project = projectMembersTarget();
    if (!project) return;
    projectMembersMessage.set(null);
    try {
      await setProjectMember(project.id, member.user_id, role);
      await refreshProjectMembers(project);
    } catch (error) {
      projectMembersMessage.set(describeError(error));
    }
  };

  const removeProjectMemberAction = async (member: ProjectMember): Promise<void> => {
    const project = projectMembersTarget();
    if (!project) return;
    const result = await AlertDialog.show({
      closeOnBackdropPress: true,
      title: "移除项目协作者？",
      description: `${member.display_name || member.email} 将失去这个项目的访问权限。`,
      actions: [
        { id: "cancel", label: "取消", role: "cancel" },
        { id: "remove", label: "移除", role: "destructive" },
      ],
    });
    if (result.action !== "remove") return;
    projectMembersMessage.set(null);
    try {
      await removeProjectMember(project.id, member.user_id);
      await refreshProjectMembers(project);
    } catch (error) {
      projectMembersMessage.set(describeError(error));
    }
  };

  const resetCollab = (): void => {
    collabSeq += 1;
    if (collabEditTimer !== null) {
      clearTimeout(collabEditTimer);
      collabEditTimer = null;
    }
    if (collabPresenceTimer !== null) {
      clearTimeout(collabPresenceTimer);
      collabPresenceTimer = null;
    }
    collabPendingCursor = null;
    collab?.close();
    collab = null;
    collabArtifactId = null;
    collabConnecting = null;
    collabClientId = "";
    collabBaseVersion = 0;
    collabInFlight = null;
    collabDirty = false;
    collabConnected.set(false);
    collabCanWrite.set(false);
    collabParticipants.set([]);
    collabStatus.set(null);
  };

  const applyCollabArtifact = (
    artifact: Artifact,
    content = artifact.content,
    title = artifact.title,
    language = artifact.language,
  ): void => {
    artifactTitle.set(title);
    artifactLanguage.set(language);
    artifactContent.set(content);
    artifacts.update((list) =>
      list.map((item) =>
        item.id === artifact.id
          ? { ...item, ...artifact, title, language, content }
          : item,
      ),
    );
  };

  const flushCollabEdit = (force = false): void => {
    if (!collab || !collabConnected() || !collabCanWrite() || collabInFlight) return;
    if (!collabDirty && !force) return;
    const content = artifactContent();
    const title = artifactTitle();
    const language = artifactLanguage();
    const opId = localId("op");
    collabInFlight = { opId, content, title, language };
    collabDirty = false;
    collab.sendEdit({
      baseVersion: collabBaseVersion,
      opId,
      title: title.trim() ? title : undefined,
      language,
      content,
    });
  };

  const scheduleCollabFlush = (): void => {
    if (collabEditTimer !== null) clearTimeout(collabEditTimer);
    collabEditTimer = setTimeout(() => {
      collabEditTimer = null;
      flushCollabEdit();
    }, 220);
  };

  const queueCollabEdit = (): void => {
    if (!collabConnected() || !collabCanWrite()) return;
    collabDirty = true;
    scheduleCollabFlush();
  };

  const sendCollabPresence = (cursor: CursorPosition): void => {
    if (!collab || !collabConnected() || !collabCanWrite()) return;
    collabPendingCursor = cursor;
    if (collabPresenceTimer !== null) return;
    collabPresenceTimer = setTimeout(() => {
      collabPresenceTimer = null;
      const pending = collabPendingCursor;
      collabPendingCursor = null;
      if (pending && collab) collab.sendPresence(pending);
    }, 120);
  };

  const connectCollab = async (artifact: Artifact): Promise<void> => {
    if (
      collabArtifactId === artifact.id &&
      (collab !== null || collabConnecting === artifact.id)
    ) {
      return;
    }
    resetCollab();
    if (!canvasOpen()) return;
    const seq = collabSeq;
    collabArtifactId = artifact.id;
    collabConnecting = artifact.id;
    collabBaseVersion = artifact.version;
    collabStatus.set("协作连接中…");
    try {
      const conn = await openArtifactCollab(
        artifact.id,
        {
          onSync: (message) => {
            if (seq !== collabSeq) return;
            collabClientId = message.client_id;
            collabBaseVersion = message.artifact.version;
            collabConnecting = null;
            collabConnected.set(true);
            collabCanWrite.set(message.can_write);
            collabParticipants.set(message.participants);
            collabStatus.set(presenceLabel(message.participants));
            if (!collabInFlight && !collabDirty) applyCollabArtifact(message.artifact);
          },
          onParticipants: (participants) => {
            if (seq !== collabSeq) return;
            collabParticipants.set(participants);
            collabStatus.set(presenceLabel(participants));
          },
          onPresence: (clientId, cursor) => {
            if (seq !== collabSeq) return;
            collabParticipants.update((list) =>
              withParticipantCursor(list, clientId, cursor),
            );
          },
          onUpdate: (message) => {
            if (seq !== collabSeq) return;
            const own =
              message.author_client_id === collabClientId &&
              collabInFlight?.opId === message.op_id;
            if (own && collabInFlight) {
              const sent = collabInFlight;
              collabInFlight = null;
              collabBaseVersion = message.artifact.version;
              const local = artifactContent();
              const nextContent =
                local === sent.content
                  ? message.artifact.content
                  : rebaseLocalEdit(sent.content, local, message.artifact.content);
              const nextTitle =
                artifactTitle() === sent.title
                  ? message.artifact.title
                  : artifactTitle();
              const nextLanguage =
                artifactLanguage() === sent.language
                  ? message.artifact.language
                  : artifactLanguage();
              applyCollabArtifact(
                message.artifact,
                nextContent,
                nextTitle,
                nextLanguage,
              );
              artifactMessage.set(
                message.overlapping > 0
                  ? `已合并为版本 ${message.artifact.version}`
                  : `已同步为版本 ${message.artifact.version}`,
              );
              if (
                collabDirty ||
                nextContent !== message.artifact.content ||
                nextTitle !== message.artifact.title ||
                nextLanguage !== message.artifact.language
              ) {
                collabDirty = true;
                scheduleCollabFlush();
              }
              return;
            }
            if (collabInFlight || collabDirty) return;
            collabBaseVersion = message.artifact.version;
            applyCollabArtifact(message.artifact);
          },
          onConflict: (message) => {
            if (seq !== collabSeq) return;
            collabInFlight = null;
            collabDirty = false;
            collabBaseVersion = message.artifact.version;
            applyCollabArtifact(message.artifact);
            artifactMessage.set("已同步最新版本");
          },
          onError: (message) => {
            if (seq !== collabSeq) return;
            collabStatus.set(`协作错误：${message}`);
          },
          onClose: () => {
            if (seq !== collabSeq) return;
            collabConnecting = null;
            collabConnected.set(false);
            collabStatus.set("协作连接已断开，可继续编辑并保存");
          },
        },
        { name: displayName() || "成员" },
      );
      if (seq !== collabSeq) {
        conn.close();
        return;
      }
      collab = conn;
    } catch (error) {
      if (seq !== collabSeq) return;
      collabConnecting = null;
      collabStatus.set("协作连接不可用，可继续离线编辑并保存");
      console.warn("artifact collab failed:", describeError(error));
    }
  };

  const collabDecorations = (): Array<{
    range: { start: CursorPosition; end: CursorPosition };
    label: string;
    labelStyle: { backgroundColor: string; color: string };
  }> => {
    const remote = collabParticipants().filter(
      (participant) =>
        participant.client_id !== collabClientId &&
        participant.can_write &&
        Boolean(participant.cursor),
    );
    if (remote.length === 0) return [];
    const lines = artifactContent().split("\n");
    return remote.map((participant) => {
      const cursor = participant.cursor!;
      const line = Math.max(0, Math.min(cursor.line, Math.max(0, lines.length - 1)));
      const column = Math.max(
        0,
        Math.min(cursor.column, lines[line]?.length ?? 0),
      );
      return {
        range: {
          start: { line, column },
          end: { line, column },
        },
        label: participant.name,
        labelStyle: {
          backgroundColor: participant.color,
          color: token("primary-foreground"),
        },
      };
    });
  };

  const slides = (): ArtifactSlide[] => parseArtifactSlides(artifactContent());

  const slideIndex = (): number =>
    Math.min(selectedSlideIndex(), Math.max(0, slides().length - 1));

  const currentSlide = (): ArtifactSlide =>
    slides()[slideIndex()] ?? { title: "", body: "" };

  const updateSlide = (field: "title" | "body", value: string): void => {
    const list = slides();
    const index = slideIndex();
    const next = list.map((slide, itemIndex) =>
      itemIndex === index ? { ...slide, [field]: value } : slide,
    );
    artifactContent.set(serializeArtifactSlides(next));
    queueCollabEdit();
  };

  const addSlide = (): void => {
    const next = [...slides(), { title: "", body: "" }];
    artifactContent.set(serializeArtifactSlides(next));
    selectedSlideIndex.set(next.length - 1);
    queueCollabEdit();
  };

  const removeSlide = (): void => {
    const list = slides();
    if (list.length <= 1) {
      artifactContent.set(serializeArtifactSlides([{ title: "", body: "" }]));
      selectedSlideIndex.set(0);
    } else {
      const index = slideIndex();
      const next = list.filter((_, itemIndex) => itemIndex !== index);
      artifactContent.set(serializeArtifactSlides(next));
      selectedSlideIndex.set(Math.min(index, next.length - 1));
    }
    queueCollabEdit();
  };

  const loadArtifactComments = async (artifactId: string): Promise<void> => {
    try {
      const rows = await listArtifactComments(artifactId);
      if (activeArtifactId() === artifactId) artifactComments.set(rows);
    } catch (error) {
      if (activeArtifactId() === artifactId) {
        artifactCommentMessage.set(describeError(error));
      }
    }
  };

  const addArtifactComment = async (): Promise<void> => {
    const artifactId = activeArtifactId();
    const body = artifactCommentBody().trim();
    if (!artifactId || !body) return;
    artifactCommentBusy.set(true);
    artifactCommentMessage.set(null);
    try {
      const result = await createArtifactComment(artifactId, body);
      if (activeArtifactId() !== artifactId) return;
      artifactComments.update((list) => [...list, result.comment]);
      artifactCommentBody.set("");
      artifactCommentMessage.set(
        result.triggered_run_id ? "已请求 ChatGPT 修改画布" : "评论已添加",
      );
    } catch (error) {
      artifactCommentMessage.set(describeError(error));
    } finally {
      artifactCommentBusy.set(false);
    }
  };

  const resolveArtifactCommentAction = async (
    comment: ArtifactComment,
    resolved: boolean,
  ): Promise<void> => {
    const artifactId = activeArtifactId();
    if (!artifactId) return;
    try {
      const updated = await resolveArtifactComment(artifactId, comment.id, resolved);
      artifactComments.update((list) =>
        list.map((item) => (item.id === comment.id ? updated : item)),
      );
      artifactCommentMessage.set(resolved ? "评论已解决" : "评论已重新打开");
    } catch (error) {
      artifactCommentMessage.set(describeError(error));
    }
  };

  const removeArtifactComment = async (comment: ArtifactComment): Promise<void> => {
    const artifactId = activeArtifactId();
    if (!artifactId) return;
    try {
      await deleteArtifactComment(artifactId, comment.id);
      artifactComments.update((list) => list.filter((item) => item.id !== comment.id));
      artifactCommentMessage.set("评论已删除");
    } catch (error) {
      artifactCommentMessage.set(describeError(error));
    }
  };

  const selectArtifact = (artifact: Artifact | null): void => {
    activeArtifactId.set(artifact?.id ?? null);
    artifactTitle.set(artifact?.title ?? "");
    artifactKind.set(artifact?.kind ?? "auto");
    artifactLanguage.set(artifact?.language ?? "markdown");
    artifactContent.set(artifact?.content ?? "");
    selectedSlideIndex.set(0);
    artifactMessage.set(null);
    artifactComments.set([]);
    artifactCommentBody.set("");
    artifactCommentMessage.set(null);
    if (artifact) {
      void connectCollab(artifact);
      void loadArtifactComments(artifact.id);
    } else {
      resetCollab();
    }
  };

  const refreshArtifacts = async (
    sessionId: string,
    selectFirst = false,
  ): Promise<void> => {
    const seq = ++artifactsSeq;
    try {
      const rows = await listArtifacts(sessionId);
      if (seq !== artifactsSeq || !canvasOpen()) return;
      artifacts.set(rows);
      const activeId = activeArtifactId();
      const active = rows.find((artifact) => artifact.id === activeId);
      if (active) selectArtifact(active);
      else if (selectFirst && rows.length > 0) selectArtifact(rows[0]);
      else if (selectFirst) selectArtifact(null);
    } catch (error) {
      if (seq === artifactsSeq) artifactMessage.set(describeError(error));
    }
  };

  const refreshArtifactShares = async (artifactId: string): Promise<void> => {
    const seq = ++artifactSharesSeq;
    try {
      const rows = await listArtifactShares(artifactId);
      if (seq === artifactSharesSeq && artifactShareTargetId() === artifactId) {
        artifactShares.set(rows);
      }
    } catch (error) {
      if (seq === artifactSharesSeq && artifactShareTargetId() === artifactId) {
        artifactShareMessage.set(describeError(error));
      }
    }
  };

  const openArtifactShareDialog = (artifact: Artifact): void => {
    artifactShareTargetId.set(artifact.id);
    artifactShareOpen.set(true);
    artifactSharesSeq += 1;
    artifactShareMessage.set(null);
    artifactShareUrl.set(null);
    artifactShares.set([]);
    void refreshArtifactShares(artifact.id);
  };

  const closeArtifactShareDialog = (): void => {
    artifactShareOpen.set(false);
    artifactShareTargetId.set(null);
    artifactSharesSeq += 1;
    artifactShares.set([]);
    artifactShareUrl.set(null);
    artifactShareMessage.set(null);
    artifactShareBusy.set(false);
  };

  const createArtifactShareLink = async (): Promise<void> => {
    const artifactId = artifactShareTargetId();
    if (!artifactId) return;
    artifactShareBusy.set(true);
    artifactShareMessage.set(null);
    try {
      const created = await createArtifactShare(artifactId);
      artifactShareUrl.set(`${apiBaseUrl().replace(/\/+$/, "")}${created.path}`);
      await refreshArtifactShares(artifactId);
    } catch (error) {
      artifactShareMessage.set(describeError(error));
    } finally {
      artifactShareBusy.set(false);
    }
  };

  const copyArtifactShareLink = async (): Promise<void> => {
    const url = artifactShareUrl();
    if (!url) return;
    try {
      const result = await Clipboard.writeText(url);
      artifactShareMessage.set(result === "failed" ? "复制失败" : "分享链接已复制");
    } catch (error) {
      artifactShareMessage.set(describeError(error));
    }
  };

  const revokeArtifactShareLink = async (share: ArtifactShare): Promise<void> => {
    const artifactId = artifactShareTargetId();
    if (!artifactId) return;
    const result = await AlertDialog.show({
      closeOnBackdropPress: true,
      title: "撤销画布分享链接？",
      description: "撤销后，其他用户将无法查看或导入这个画布。",
      actions: [
        { id: "cancel", label: "取消", role: "cancel" },
        { id: "revoke", label: "撤销", role: "destructive" },
      ],
    });
    if (result.action !== "revoke") return;
    try {
      await revokeArtifactShare(share.id);
      artifactShareUrl.set(null);
      artifactShareMessage.set("链接已撤销");
      await refreshArtifactShares(artifactId);
    } catch (error) {
      artifactShareMessage.set(describeError(error));
    }
  };

  const loadArtifactVersions = async (artifactId: string): Promise<void> => {
    artifactHistoryBusy.set(true);
    try {
      const rows = await listArtifactVersions(artifactId);
      if (artifactHistoryTargetId() === artifactId) {
        artifactVersions.set(rows);
      }
    } catch (error) {
      if (artifactHistoryTargetId() === artifactId) {
        artifactHistoryMessage.set(describeError(error));
      }
    } finally {
      if (artifactHistoryTargetId() === artifactId) {
        artifactHistoryBusy.set(false);
      }
    }
  };

  const openArtifactHistory = (artifact: Artifact): void => {
    artifactHistoryTargetId.set(artifact.id);
    artifactHistoryOpen.set(true);
    artifactVersions.set([]);
    artifactHistoryMessage.set(null);
    void loadArtifactVersions(artifact.id);
  };

  const closeArtifactHistory = (): void => {
    artifactHistoryOpen.set(false);
    artifactHistoryTargetId.set(null);
    artifactVersions.set([]);
    artifactHistoryMessage.set(null);
    artifactHistoryBusy.set(false);
  };

  const restoreArtifact = async (version: number): Promise<void> => {
    const artifactId = artifactHistoryTargetId();
    if (!artifactId) return;
    artifactHistoryBusy.set(true);
    artifactHistoryMessage.set(null);
    try {
      const restored = await restoreArtifactVersion(artifactId, version);
      artifacts.update((list) => [
        restored,
        ...list.filter((artifact) => artifact.id !== restored.id),
      ]);
      selectArtifact(restored);
      artifactHistoryMessage.set(`已恢复为版本 ${restored.version}`);
      artifactVersions.set(await listArtifactVersions(artifactId));
    } catch (error) {
      artifactHistoryMessage.set(describeError(error));
    } finally {
      artifactHistoryBusy.set(false);
    }
  };

  const openCanvas = (): void => {
    const sessionId = activeSessionId();
    if (!sessionId) return;
    resetCollab();
    canvasOpen.set(true);
    artifactMessage.set(null);
    activeArtifactId.set(null);
    artifactTitle.set("");
    artifactKind.set("auto");
    artifactLanguage.set("markdown");
    artifactContent.set("");
    selectedSlideIndex.set(0);
    artifacts.set([]);
    void refreshArtifacts(sessionId, true);
  };

  const closeCanvas = (): void => {
    closeArtifactShareDialog();
    closeArtifactHistory();
    siteTarget.set(null);
    resetCollab();
    artifactCommentsOpen.set(false);
    artifactComments.set([]);
    artifactCommentBody.set("");
    artifactCommentMessage.set(null);
    artifactDownloadBusy.set(false);
    canvasOpen.set(false);
  };

  const newArtifactDraft = (): void => {
    selectArtifact(null);
    artifactCommentsOpen.set(false);
    artifactMessage.set(null);
  };

  const saveArtifact = async (): Promise<void> => {
    const sessionId = activeSessionId();
    const title = artifactTitle().trim();
    if (!sessionId || !title) {
      artifactMessage.set("请填写画布标题");
      return;
    }
    const activeId = activeArtifactId();
    if (activeId && collabConnected() && collabCanWrite()) {
      if (collabEditTimer !== null) {
        clearTimeout(collabEditTimer);
        collabEditTimer = null;
      }
      collabDirty = true;
      artifactMessage.set("正在保存…");
      flushCollabEdit(true);
      return;
    }
    artifactBusy.set(true);
    artifactMessage.set(null);
    try {
      const kindChoice = artifactKind();
      const createKind: Artifact["kind"] =
        kindChoice === "auto"
          ? artifactDefaults(artifactContent()).kind
          : kindChoice;
      const createLanguage =
        createKind === "presentation" ? "slides" : artifactLanguage().trim();
      const saved = activeId
        ? await updateArtifact(activeId, {
            title,
            language: artifactLanguage().trim(),
            content: artifactContent(),
          })
        : await createArtifact(sessionId, {
            title,
            kind: createKind,
            language: createLanguage,
            content: artifactContent(),
          });
      artifacts.update((list) => [
        saved,
        ...list.filter((artifact) => artifact.id !== saved.id),
      ]);
      if (activeId) resetCollab();
      selectArtifact(saved);
      artifactMessage.set(activeId ? `已保存为版本 ${saved.version}` : "画布已创建");
    } catch (error) {
      artifactMessage.set(describeError(error));
    } finally {
      artifactBusy.set(false);
    }
  };

  const copyArtifact = async (): Promise<void> => {
    if (!artifactContent()) return;
    try {
      const result = await Clipboard.writeText(artifactContent());
      artifactMessage.set(result === "failed" ? "复制失败" : "画布内容已复制");
    } catch (error) {
      artifactMessage.set(describeError(error));
    }
  };

  const downloadArtifact = async (): Promise<void> => {
    const artifactId = activeArtifactId();
    if (!artifactId) return;
    artifactDownloadBusy.set(true);
    artifactMessage.set("正在准备下载…");
    try {
      const ticket = await createArtifactExport(artifactId);
      const url = `${apiBaseUrl().replace(/\/+$/, "")}${ticket.path}`;
      const result = await openUrl(url);
      artifactMessage.set(
        result.opened ? `已打开下载：${ticket.filename}` : "无法打开下载链接",
      );
    } catch (error) {
      artifactMessage.set(describeError(error));
    } finally {
      artifactDownloadBusy.set(false);
    }
  };

  const removeArtifact = async (): Promise<void> => {
    const id = activeArtifactId();
    if (!id) return;
    const result = await AlertDialog.show({
      closeOnBackdropPress: true,
      title: "删除画布？",
      description: "删除后无法恢复。",
      actions: [
        { id: "cancel", label: "取消", role: "cancel" },
        { id: "delete", label: "删除", role: "destructive" },
      ],
    });
    if (result.action !== "delete") return;
    try {
      if (artifactShareTargetId() === id) closeArtifactShareDialog();
      if (artifactHistoryTargetId() === id) closeArtifactHistory();
      resetCollab();
      await deleteArtifact(id);
      const remaining = artifacts().filter((artifact) => artifact.id !== id);
      artifacts.set(remaining);
      if (remaining.length > 0) selectArtifact(remaining[0]);
      else newArtifactDraft();
      artifactMessage.set("画布已删除");
    } catch (error) {
      artifactMessage.set(describeError(error));
    }
  };

  const saveMessageAsArtifact = async (message: ChatMessage): Promise<void> => {
    const sessionId = activeSessionId();
    if (!sessionId || !message.text.trim()) return;
    const defaults = artifactDefaults(message.text);
    try {
      const created = await createArtifact(sessionId, {
        title: defaults.title,
        kind: defaults.kind,
        language: defaults.language,
        content: message.text,
        message_id: message.messageId,
      });
      canvasOpen.set(true);
      artifacts.update((list) => [
        created,
        ...list.filter((artifact) => artifact.id !== created.id),
      ]);
      selectArtifact(created);
      artifactMessage.set("已从消息创建画布");
    } catch (error) {
      errorText.set(describeError(error));
    }
  };

  const applySessions = (
    list: Session[],
    opts: { keepActive?: boolean; append?: boolean } = {},
  ): void => {
    let merged = list;
    if (opts.append) {
      const seen = new Set(sessions().map((session) => session.id));
      merged = [...sessions(), ...list.filter((session) => !seen.has(session.id))];
    }
    const sorted = sortSessions(merged);
    sessions.set(sorted);
    if (opts.append) return;
    const active = activeSessionId();
    const root = branchRootId() ?? active;
    if (
      (active && lockedSessions().some((session) => session.id === active)) ||
      (root && lockedSessions().some((session) => session.id === root))
    ) {
      return;
    }
    if (root && sorted.some((session) => session.id === root)) return;
    if (active && sorted.some((session) => session.id === active)) return;
    if (opts.keepActive && active) return;
    const next = sorted.length > 0 ? sorted[0].id : null;
    activeSessionId.set(next);
    branchRootId.set(next);
    branchFamily.set([]);
    void loadSessionMessages(next);
    if (next) void refreshBranchFamily(next);
  };

  const loadSessions = async (): Promise<void> => {
    const seq = ++listSeq;
    const query = searchQuery().trim();
    try {
      const list =
        query.length > 0
          ? await searchSessions(query, { projectId: activeProjectId() })
          : await listSessions({
              projectId: activeProjectId(),
              archived: showArchived() ? true : undefined,
            });
      if (seq !== listSeq) return;
      sessionOffset = list.length;
      hasMoreSessions.set(list.length === SESSION_PAGE_SIZE);
      applySessions(list, { keepActive: query.length > 0 });
    } catch (error) {
      if (seq !== listSeq) return;
      errorText.set(describeError(error));
    }
  };

  const loadMoreSessions = async (): Promise<void> => {
    if (loadingMoreSessions() || !hasMoreSessions()) return;
    const query = searchQuery().trim();
    const offset = sessionOffset;
    loadingMoreSessions.set(true);
    try {
      const list =
        query.length > 0
          ? await searchSessions(query, {
              projectId: activeProjectId(),
              limit: SESSION_PAGE_SIZE,
              offset,
            })
          : await listSessions({
              projectId: activeProjectId(),
              archived: showArchived() ? true : undefined,
              limit: SESSION_PAGE_SIZE,
              offset,
            });
      sessionOffset += list.length;
      hasMoreSessions.set(list.length === SESSION_PAGE_SIZE);
      applySessions(list, { append: true });
    } catch (error) {
      errorText.set(describeError(error));
    } finally {
      loadingMoreSessions.set(false);
    }
  };

  const loadProjects = async (): Promise<void> => {
    try {
      projects.set(await listProjects());
    } catch {
      // The project picker falls back to "全部项目".
    }
  };

  const loadModels = async (): Promise<void> => {
    try {
      const catalogue = await listModels();
      models.set(catalogue);
      const selected = selectedModel();
      if (selected && !catalogue.some((model) => modelKey(model) === selected)) {
        selectModel(null);
      }
    } catch {
      // The model picker stays empty; the local choice still shows.
    }
  };

  const loadStoredModel = async (): Promise<void> => {
    try {
      const stored = await Storage.getItem(MODEL_STORAGE_KEY);
      if (stored) selectedModel.set(stored);
    } catch (error) {
      console.warn("read model failed:", describeError(error));
    }
  };

  const loadAgents = async (): Promise<void> => {
    try {
      const rows = await listAgents();
      agents.set(rows);
      const selected = selectedAgentId();
      if (selected && !rows.some((agent) => agent.id === selected)) {
        selectedAgentId.set(null);
        void Storage.removeItem(AGENT_STORAGE_KEY).catch(() => {});
      }
    } catch {
      // The assistant picker falls back to the general assistant.
    }
  };

  const loadMcpServers = async (): Promise<void> => {
    try {
      const config = await getTeamConfig().catch(() => null);
      const rows = config?.mcp_servers ?? (await listMcpServers());
      teamPlugins.set(config?.plugins ?? []);
      mcpServers.set(rows);
      selectedMcpAccounts.update((current) => {
        const next: Record<string, string> = {};
        for (const [serverId, connectionId] of Object.entries(current)) {
          const server = rows.find(
            (item) => item.id === serverId && item.enabled && item.oauth_enabled,
          );
          if (
            server?.oauth_connections?.some(
              (connection) => connection.id === connectionId,
            )
          ) {
            next[serverId] = connectionId;
          }
        }
        return next;
      });
    } catch {
      // The connector selector stays empty on older gateways.
    }
  };

  const ensureComposerCollections = (): void => {
    if (composerCollectionsRequested) return;
    composerCollectionsRequested = true;
    const epoch = composerContextEpoch;
    composerCollectionsLoading.set(true);
    composerCollectionsError.set(null);
    void listCollections()
      .then((rows) => {
        if (epoch !== composerContextEpoch) return;
        composerCollections.set(rows);
        selectedKnowledgeCollectionIds.update((current) =>
          current.filter((id) => rows.some((collection) => collection.id === id)),
        );
      })
      .catch((error) => {
        if (epoch !== composerContextEpoch) return;
        composerCollectionsRequested = false;
        composerCollectionsError.set(describeError(error));
      })
      .finally(() => {
        if (epoch === composerContextEpoch) {
          composerCollectionsLoading.set(false);
        }
      });
  };

  const ensureComposerFiles = (): void => {
    if (composerFilesRequested) return;
    composerFilesRequested = true;
    const epoch = composerContextEpoch;
    composerFilesLoading.set(true);
    composerFilesError.set(null);
    void listUserFiles({ limit: 200 })
      .then((rows) => {
        if (epoch !== composerContextEpoch) return;
        composerFiles.set(rows);
      })
      .catch((error) => {
        if (epoch !== composerContextEpoch) return;
        composerFilesRequested = false;
        composerFilesError.set(describeError(error));
      })
      .finally(() => {
        if (epoch === composerContextEpoch) {
          composerFilesLoading.set(false);
        }
      });
  };

  const selectedMcpAccountOverrides = (): Array<{
    server_id: string;
    connection_id: string;
  }> =>
    Object.entries(selectedMcpAccounts()).map(([server_id, connection_id]) => ({
      server_id,
      connection_id,
    }));

  const selectMcpAccount = (
    serverId: string,
    connectionId: string | null,
  ): void => {
    selectedMcpAccounts.update((current) => {
      const next = { ...current };
      if (connectionId) next[serverId] = connectionId;
      else delete next[serverId];
      return next;
    });
  };

  const loadPrompts = async (): Promise<void> => {
    try {
      prompts.set(await listPrompts());
    } catch {
      // The prompt library is optional; the dialog still lets the user save one.
    }
  };

  const loadStoredRunOptions = async (): Promise<void> => {
    try {
      const [storedAgent, storedReasoning, storedPermission] = await Promise.all([
        Storage.getItem(AGENT_STORAGE_KEY),
        Storage.getItem(REASONING_STORAGE_KEY),
        Storage.getItem(PERMISSION_MODE_STORAGE_KEY),
      ]);
      if (storedAgent) selectedAgentId.set(storedAgent);
      if (
        storedReasoning === "minimal" ||
        storedReasoning === "low" ||
        storedReasoning === "medium" ||
        storedReasoning === "high"
      ) {
        reasoningEffort.set(storedReasoning);
      }
      if (
        storedPermission === "request" ||
        storedPermission === "approve_for_me" ||
        storedPermission === "full_access"
      ) {
        permissionMode.set(storedPermission);
      }
    } catch (error) {
      console.warn("read run options failed:", describeError(error));
    }
  };

  const updateNotificationBadge = (rows: NotificationItem[]): void => {
    void Notifications.setBadge(rows.filter((item) => !item.read_at).length).catch(
      () => {},
    );
  };

  const refreshSystemNotificationPermission = async (): Promise<void> => {
    try {
      systemNotificationPermission.set(await Notifications.permission());
    } catch {
      systemNotificationPermission.set("unavailable");
    }
  };

  const showSystemNotification = async (item: NotificationItem): Promise<void> => {
    try {
      const permission = await Notifications.permission();
      systemNotificationPermission.set(permission);
      if (permission !== "granted") return;
      await Notifications.show({
        id: `lanting:${item.id}`,
        title: item.title,
        body: item.body,
      });
    } catch {
      // System notifications are optional on unsupported platforms.
    }
  };

  const enableSystemNotifications = async (): Promise<void> => {
    try {
      const permission = await Notifications.requestPermission();
      systemNotificationPermission.set(permission);
      if (permission === "granted") {
        const latest = notifications().find((item) => !item.read_at);
        if (latest) await showSystemNotification(latest);
      }
    } catch {
      systemNotificationPermission.set("unavailable");
    }
  };

  const stopNotificationPolling = (): void => {
    if (notificationPollTimer !== null) {
      clearTimeout(notificationPollTimer);
      notificationPollTimer = null;
    }
  };

  const startNotificationPolling = (): void => {
    if (notificationPollTimer !== null) return;
    notificationPollTimer = setTimeout(() => {
      notificationPollTimer = null;
      void loadNotifications().finally(() => startNotificationPolling());
    }, 20000);
  };

  const loadNotifications = async (): Promise<void> => {
    try {
      const rows = await listNotifications(50);
      const previous = seenNotificationIds;
      seenNotificationIds = new Set(rows.map((item) => item.id));
      if (previous) {
        for (const item of rows) {
          if (!item.read_at && !previous.has(item.id)) {
            void showSystemNotification(item);
          }
        }
      }
      notifications.set(rows);
      updateNotificationBadge(rows);
    } catch {
      // Notifications are optional for older gateways and offline fixtures.
    }
  };

  const markOneNotification = async (id: string): Promise<void> => {
    try {
      const updated = await markNotificationRead(id);
      notifications.update((list) =>
        list.map((item) => (item.id === id ? updated : item)),
      );
      updateNotificationBadge(notifications());
    } catch (error) {
      errorText.set(describeError(error));
    }
  };

  const markAllNotifications = async (): Promise<void> => {
    try {
      await markAllNotificationsRead();
      const now = new Date().toISOString();
      notifications.update((list) =>
        list.map((item) => (item.read_at ? item : { ...item, read_at: now })),
      );
      updateNotificationBadge(notifications());
    } catch (error) {
      errorText.set(describeError(error));
    }
  };

  const openNotificationLink = (link: string): void => {
    if (!link.startsWith("session:")) return;
    const sessionId = link.slice("session:".length);
    notificationsOpen.set(false);
    if (sessionId) selectSession(sessionId);
  };

  const openActivityLink = (link: string): void => {
    if (!link.startsWith("session:")) return;
    const sessionId = link.slice("session:".length);
    activityOpen.set(false);
    if (sessionId) selectSession(sessionId);
  };

  const loadWorkspaceDefaultModel = async (): Promise<void> => {
    try {
      const settings = await getSpaceSettings();
      const configured = settings.default_model?.trim() ?? "";
      const option = models().find(
        (model) =>
          model.id === configured ||
          modelKey(model) === configured,
      );
      const fallback = option ? modelKey(option) : configured || null;
      workspaceDefaultModel.set(fallback);
    } catch {
      workspaceDefaultModel.set(null);
    }
  };

  const loadWorkspaceData = async (): Promise<void> => {
    await Promise.all([
      loadSessions(),
      loadProjects(),
      loadModels(),
      loadAgents(),
      loadMcpServers(),
      loadPrompts(),
      refreshUsage(),
      loadNotifications(),
    ]);
    await loadWorkspaceDefaultModel();
  };

  const refreshAccountState = async (): Promise<void> => {
    accounts.set(await loadAccounts());
    activeAccountId.set(await getActiveAccountId());
  };

  const refreshActiveLocalProject = async (
    projectId: string | null = activeProjectId(),
  ): Promise<void> => {
    const userId = activeAccountId();
    if (!projectId || !userId) {
      activeLocalProjectPath.set(null);
      return;
    }
    const binding = await loadLocalProjectWorkspace(projectId, userId).catch(
      () => null,
    );
    activeLocalProjectPath.set(binding?.path ?? null);
  };

  const refreshWorkspace = async (): Promise<void> => {
    await refreshAccountState();
    const token = await readToken();
    if (!token) {
      needsAuth.set(true);
      return;
    }
    try {
      const authConfig = await getAuthConfig();
      experimental.set(authConfig.features?.experimental ?? true);
      const current = await getMe();
      needsAuth.set(false);
      await rememberActiveAccount({
        user_id: current.user_id,
        email: current.email,
        display_name: current.display_name ?? "",
      });
      await refreshAccountState();
      spaces.set(current.memberships);
      displayName.set(current.display_name ?? "");
      const preferences = current.preferences ?? {};
      showArchived.set(Boolean(preferences.show_archived));
      speechVoice.set(parseTtsVoice(preferences.tts_voice));
      speechLanguage.set(parseSpeechLanguage(preferences.speech_language));
      const configuredMaxSteps = preferences.tool_max_steps;
      maxToolSteps.set(
        typeof configuredMaxSteps === "number" &&
          Number.isInteger(configuredMaxSteps) &&
          configuredMaxSteps >= 0 &&
          configuredMaxSteps <= 1000
          ? configuredMaxSteps
          : 0,
      );
      if (
        !selectedModel() &&
        typeof preferences.default_model === "string" &&
        preferences.default_model.trim()
      ) {
        selectedModel.set(preferences.default_model.trim());
      }
      let selected = await readActiveSpace();
      if (!selected || !current.memberships.some((item) => item.space_id === selected)) {
        selected = current.memberships[0]?.space_id ?? null;
        await writeActiveSpace(selected);
      }
      activeSpace.set(selected);
      if (selected) {
        await loadWorkspaceData();
        await refreshActiveLocalProject();
        startNotificationPolling();
      } else {
        sessions.set([]);
        projects.set([]);
        models.set([]);
        usage.set(null);
        clearComposerContextData();
        clearMessages();
        statusText.set("请先在“设置 → 团队”接受空间邀请");
      }
    } catch (error) {
      const apiError = error as { status?: number; code?: string } | null;
      if (
        apiError &&
        (apiError.status === 401 ||
          apiError.code === "ERR_NO_TOKEN" ||
          apiError.code === "password_change_required" ||
          apiError.code === "setup_required")
      ) {
        needsAuth.set(true);
        return;
      }
      // Older gateways and offline fixtures may not expose /me yet. Fall
      // back to the legacy implicit active space so chat remains usable.
      console.warn("workspace discovery failed:", describeError(error));
      experimental.set(true);
      spaces.set([]);
      activeSpace.set(await readActiveSpace());
      await loadWorkspaceData();
      startNotificationPolling();
    }
  };

  const selectSpace = (spaceId: string): void => {
    if (spaceId === activeSpace()) return;
    stop();
    workspaceDefaultModel.set(null);
    setLockedChatUnlockToken(null);
    lockedSessions.set([]);
    lockedChatsOpen.set(false);
    mcpServers.set([]);
    teamPlugins.set([]);
    selectedMcpAccounts.set({});
    clearComposerContextData();
    mcpAccountsOpen.set(false);
    activeSpace.set(spaceId);
    activeLocalProjectPath.set(null);
    void writeActiveSpace(spaceId).then(() => {
      resetDraftState();
      activeSessionId.set(null);
      branchRootId.set(null);
      branchFamily.set([]);
      activeProjectId.set(null);
      closeProjectShareDialog();
      spaceOpen.set(false);
      activityOpen.set(false);
      searchOpen.set(false);
      pendingAttachments.set([]);
      editMessage.set(null);
      clearMessages();
      errorText.set(null);
      statusText.set(null);
      void loadWorkspaceData();
    });
  };

  const logout = async (): Promise<void> => {
    stop();
    addAccountBackupToken = null;
    addAccountBackupRefresh = null;
    authGateMode.set("login");
    setLockedChatUnlockToken(null);
    lockedSessions.set([]);
    lockedChatsOpen.set(false);
    mcpServers.set([]);
    teamPlugins.set([]);
    selectedMcpAccounts.set({});
    clearComposerContextData();
    mcpAccountsOpen.set(false);
    stopNotificationPolling();
    seenNotificationIds = null;
    const currentAccount = activeAccountId();
    if (currentAccount) {
      const remaining = await removeStoredAccount(currentAccount);
      accounts.set(remaining);
      activeAccountId.set(null);
    }
    notifications.set([]);
    notificationsOpen.set(false);
    spaceOpen.set(false);
    activityOpen.set(false);
    searchOpen.set(false);
    void Notifications.closeAll().catch(() => {});
    void Notifications.setBadge(0).catch(() => {});
    await clearOidcSession();
    await writeActiveSpace(null);
    spaces.set([]);
    activeSpace.set(null);
    workspaceDefaultModel.set(null);
    sessions.set([]);
    projects.set([]);
    models.set([]);
    agents.set([]);
    prompts.set([]);
    promptOpen.set(false);
    usage.set(null);
    clearMessages();
    resetDraftState();
    activeSessionId.set(null);
    branchRootId.set(null);
    branchFamily.set([]);
    activeProjectId.set(null);
    activeLocalProjectPath.set(null);
    settingsOpen.set(false);
    exportOpen.set(false);
    shareOpen.set(false);
    shareUrl.set(null);
    shareMessage.set(null);
    shares.set([]);
    closeProjectShareDialog();
    closeProjectMembers();
    editMessage.set(null);
    editDraft.set("");
    resetCollab();
    closeArtifactShareDialog();
    closeArtifactHistory();
    siteTarget.set(null);
    canvasOpen.set(false);
    artifacts.set([]);
    activeArtifactId.set(null);
    artifactTitle.set("");
    artifactKind.set("auto");
    artifactLanguage.set("markdown");
    artifactContent.set("");
    selectedSlideIndex.set(0);
    artifactMessage.set(null);
    artifactDownloadBusy.set(false);
    pendingAttachments.set([]);
    feedback.set({});
    hasMoreSessions.set(false);
    loadingMoreSessions.set(false);
    sessionOffset = 0;
    statusText.set("已退出登录");
    needsAuth.set(accounts().length === 0);
  };

  const switchAccount = async (userId: string): Promise<void> => {
    if (userId === activeAccountId()) return;
    stop();
    setLockedChatUnlockToken(null);
    lockedSessions.set([]);
    lockedChatsOpen.set(false);
    mcpServers.set([]);
    teamPlugins.set([]);
    selectedMcpAccounts.set({});
    clearComposerContextData();
    mcpAccountsOpen.set(false);
    stopNotificationPolling();
    seenNotificationIds = null;
    errorText.set(null);
    try {
      await switchStoredAccount(userId);
      activeAccountId.set(userId);
      notifications.set([]);
      notificationsOpen.set(false);
      spaceOpen.set(false);
      activityOpen.set(false);
      searchOpen.set(false);
      settingsOpen.set(false);
      sessions.set([]);
      projects.set([]);
      models.set([]);
      agents.set([]);
      prompts.set([]);
      usage.set(null);
      clearMessages();
      resetDraftState();
      activeSessionId.set(null);
      branchRootId.set(null);
      branchFamily.set([]);
      activeProjectId.set(null);
      activeLocalProjectPath.set(null);
      workspaceDefaultModel.set(null);
      selectedModel.set(null);
      selectedAgentId.set(null);
      reasoningEffort.set(null);
      activeSpace.set(null);
      resetCollab();
      closeArtifactShareDialog();
      closeArtifactHistory();
      siteTarget.set(null);
      canvasOpen.set(false);
      artifacts.set([]);
      activeArtifactId.set(null);
      await refreshWorkspace();
      statusText.set("已切换账号");
    } catch (error) {
      errorText.set(describeError(error));
    }
  };

  const addAccount = (): void => {
    void (async () => {
      addAccountBackupToken = await readToken();
      addAccountBackupRefresh = await loadRefreshToken().catch(() => null);
      settingsOpen.set(false);
      authGateMode.set("add-account");
      needsAuth.set(true);
    })();
  };

  const cancelAddAccount = async (): Promise<void> => {
    if (addAccountBackupToken) await writeToken(addAccountBackupToken);
    else await clearToken();
    if (addAccountBackupRefresh) {
      await storeRefreshToken(addAccountBackupRefresh).catch(() => {});
    } else {
      await removeRefreshToken().catch(() => {});
    }
    addAccountBackupToken = null;
    addAccountBackupRefresh = null;
    authGateMode.set("login");
    needsAuth.set(false);
    await refreshWorkspace();
    statusText.set("已取消添加账号");
  };

  const finishAddAccount = async (): Promise<void> => {
    addAccountBackupToken = null;
    addAccountBackupRefresh = null;
    authGateMode.set("login");
    needsAuth.set(false);
    await refreshWorkspace();
  };

  const selectModel = (value: string | null): void => {
    selectedModel.set(value);
    if (value) {
      void Storage.setItem(MODEL_STORAGE_KEY, value).catch((error) =>
        console.warn("save model failed:", describeError(error)),
      );
    } else {
      void Storage.removeItem(MODEL_STORAGE_KEY).catch((error) =>
        console.warn("clear model failed:", describeError(error)),
      );
    }
  };

  const selectAgent = (value: string | null): void => {
    selectedAgentId.set(value);
    if (value) {
      void Storage.setItem(AGENT_STORAGE_KEY, value).catch((error) =>
        console.warn("save agent failed:", describeError(error)),
      );
      const agent = agents().find((item) => item.id === value);
      if (
        agent &&
        agent.knowledge_collection_ids.length > 0
      ) {
        selectedKnowledgeCollectionIds.update((current) =>
          current.filter((id) =>
            agent.knowledge_collection_ids.includes(id),
          ),
        );
      }
      if (agent?.model) {
        const found = models().find(
          (model) => model.id === agent.model || `${model.provider}:${model.id}` === agent.model,
        );
        selectModel(found ? `${found.provider}:${found.id}` : null);
      }
    } else {
      void Storage.removeItem(AGENT_STORAGE_KEY).catch((error) =>
        console.warn("clear agent failed:", describeError(error)),
      );
    }
  };

  const selectReasoning = (value: ReasoningEffort | null): void => {
    reasoningEffort.set(value);
    if (value) {
      void Storage.setItem(REASONING_STORAGE_KEY, value).catch((error) =>
        console.warn("save reasoning effort failed:", describeError(error)),
      );
    } else {
      void Storage.removeItem(REASONING_STORAGE_KEY).catch((error) =>
        console.warn("clear reasoning effort failed:", describeError(error)),
      );
    }
  };

  const selectPermissionMode = (value: PermissionMode): void => {
    permissionMode.set(value);
    void Storage.setItem(PERMISSION_MODE_STORAGE_KEY, value).catch((error) =>
      console.warn("save permission mode failed:", describeError(error)),
    );
  };

  const selectedReasoningEffort = (): ReasoningEffort | null => {
    const effort = reasoningEffort();
    if (!effort) return null;
    const key = selectedModel();
    const model = models().find(
      (item) => modelKey(item) === key || item.id === key,
    );
    return model?.capabilities.reasoning ? effort : null;
  };

  const applySessionUpdate = (updated: Session): void => {
    const searching = searchQuery().trim().length > 0;
    const shouldStay = searching || (showArchived() ? Boolean(updated.archived) : !updated.archived);
    if (!shouldStay) {
      const remaining = sortSessions(
        sessions().filter((session) => session.id !== updated.id),
      );
      sessions.set(remaining);
      if (activeSessionId() === updated.id || activeRootId() === updated.id) {
        const next = remaining.length > 0 ? remaining[0].id : null;
        activeSessionId.set(next);
        branchRootId.set(next);
        branchFamily.set([]);
        clearMessages();
        void loadSessionMessages(next);
      }
      return;
    }
    sessions.update((list) =>
      sortSessions(list.map((session) => (session.id === updated.id ? updated : session))),
    );
  };

  const renameSession = async (id: string, title: string): Promise<void> => {
    errorText.set(null);
    try {
      const updated = await updateSession(id, { title });
      const existing = sessions().find((session) => session.id === id);
      applySessionUpdate({ ...(existing ?? { id }), ...updated });
    } catch (error) {
      errorText.set(describeError(error));
    }
  };

  const togglePin = async (session: Session): Promise<void> => {
    errorText.set(null);
    try {
      const updated = await updateSession(session.id, { pinned: !session.pinned });
      applySessionUpdate({
        ...session,
        ...updated,
        pinned: updated.pinned ?? !session.pinned,
      });
    } catch (error) {
      errorText.set(describeError(error));
    }
  };

  const toggleArchive = async (session: Session): Promise<void> => {
    errorText.set(null);
    try {
      const updated = await updateSession(session.id, { archived: !session.archived });
      applySessionUpdate({
        ...session,
        ...updated,
        archived: updated.archived ?? !session.archived,
      });
    } catch (error) {
      errorText.set(describeError(error));
    }
  };

  const moveSessionsAction = async (
    ids: string[],
    projectId: string | null,
  ): Promise<boolean> => {
    if (ids.length === 0) return false;
    errorText.set(null);
    try {
      const result = await bulkSessions("move", {
        sessionIds: ids,
        targetProjectId: projectId,
      });
      if (result.affected === 0) return true;
      if (result.affected < ids.length) {
        await loadSessions();
        return true;
      }
      const moved = new Set(ids);
      const filter = activeProjectId();
      const leavesView = filter !== null && projectId !== filter;
      const updated = sortSessions(
        sessions().map((session) =>
          moved.has(session.id) ? { ...session, project_id: projectId } : session,
        ),
      );
      const visible = leavesView
        ? updated.filter((session) => !moved.has(session.id))
        : updated;
      sessions.set(visible);
      const active = activeSessionId();
      const root = activeRootId();
      if (
        leavesView &&
        ((active !== null && moved.has(active)) ||
          (root !== null && moved.has(root)))
      ) {
        const next = visible.length > 0 ? visible[0].id : null;
        activeSessionId.set(next);
        branchRootId.set(next);
        branchFamily.set([]);
        clearMessages();
        void loadSessionMessages(next);
      }
      return true;
    } catch (error) {
      errorText.set(describeError(error));
      return false;
    }
  };

  const confirmDeleteSession = async (session: Session): Promise<void> => {
    const result = await AlertDialog.show({
      closeOnBackdropPress: true,
      title: "删除会话？",
      description: `“${session.title || session.id}” 删除后无法恢复。`,
      actions: [
        { id: "cancel", label: "取消", role: "cancel" },
        { id: "delete", label: "删除", role: "destructive" },
      ],
    });
    if (result.action !== "delete") return;
    errorText.set(null);
    try {
      await deleteSession(session.id);
      discardSessionDraft(session.id);
      const remaining = sortSessions(
        sessions().filter((item) => item.id !== session.id),
      );
      sessions.set(remaining);
      if (activeSessionId() === session.id || activeRootId() === session.id) {
        const next = remaining.length > 0 ? remaining[0].id : null;
        activeSessionId.set(next);
        branchRootId.set(next);
        branchFamily.set([]);
        clearMessages();
        void loadSessionMessages(next);
      }
    } catch (error) {
      errorText.set(describeError(error));
    }
  };

  const lockSessionAction = async (session: Session): Promise<void> => {
    errorText.set(null);
    if (activeSessionId() === session.id || activeRootId() === session.id) {
      if (running()) stop();
    }
    try {
      const locked = await lockSession(session.id);
      const remaining = sortSessions(
        sessions().filter((item) => item.id !== session.id),
      );
      sessions.set(remaining);
      lockedSessions.update((list) => [
        { ...session, ...locked },
        ...list.filter((item) => item.id !== session.id),
      ]);
      if (activeSessionId() === session.id || activeRootId() === session.id) {
        const next = remaining.length > 0 ? remaining[0].id : null;
        activeSessionId.set(next);
        branchRootId.set(next);
        branchFamily.set([]);
        clearMessages();
        void loadSessionMessages(next);
      }
      statusText.set("会话已锁定");
    } catch (error) {
      errorText.set(describeError(error));
    }
  };

  const openLockedSession = (session: Session): void => {
    if (running()) stop();
    pendingAttachments.set([]);
    editMessage.set(null);
    errorText.set(null);
    statusText.set(null);
    if (narrow()) section.set("chat");
    void openSession(session.id, true);
  };

  const newSession = async (): Promise<void> => {
    if (running()) stop();
    errorText.set(null);
    try {
      toolPanel.set("chat");
      const created = await createSession(undefined, { projectId: activeProjectId() });
      sessions.update((list) => sortSessions([created, ...list]));
      activeSessionId.set(created.id);
      branchRootId.set(created.id);
      branchFamily.set([]);
      clearMessages();
      loadedSessionId = created.id;
      if (narrow()) section.set("chat");
    } catch (error) {
      errorText.set(describeError(error));
    }
  };

  const selectSession = (id: string): void => {
    if (id === activeSessionId() && branchFamily().length <= 1) {
      toolPanel.set("chat");
      if (narrow()) section.set("chat");
      return;
    }
    if (running()) stop();
    toolPanel.set("chat");
    pendingAttachments.set([]);
    editMessage.set(null);
    errorText.set(null);
    statusText.set(null);
    void openSession(id, true);
    if (narrow()) section.set("chat");
  };

  const openArtifactFromSpace = (artifact: Artifact): void => {
    spaceOpen.set(false);
    if (activeSessionId() !== artifact.session_id) {
      if (running()) stop();
      selectSession(artifact.session_id);
    }
    resetCollab();
    canvasOpen.set(true);
    artifactMessage.set(null);
    selectArtifact(artifact);
    void refreshArtifacts(artifact.session_id, true);
  };

  const openSearchSession = (session: Session): void => {
    searchOpen.set(false);
    selectSession(session.id);
  };

  const openSearchProject = (project: Project): void => {
    searchOpen.set(false);
    selectProject(project.id);
  };

  const openSearchArtifact = (artifact: Artifact): void => {
    searchOpen.set(false);
    openArtifactFromSpace(artifact);
  };

  const openSearchFiles = (): void => {
    searchOpen.set(false);
    spaceInitialTab.set("files");
    spaceOpen.set(true);
  };

  const openSearchKnowledge = (): void => {
    searchOpen.set(false);
    settingsInitialTab.set("knowledge");
    settingsOpen.set(true);
  };

  const newPageFromSpace = (): void => {
    if (!activeSessionId()) return;
    spaceOpen.set(false);
    openCanvas();
    newArtifactDraft();
  };

  const importSharedConversation = async (input: string): Promise<boolean> => {
    const token = shareTokenFromInput(input);
    if (!token) {
      errorText.set("分享链接或 token 无效");
      return false;
    }
    errorText.set(null);
    try {
      if (artifactShareTokenFromInput(input)) {
        const imported = await importArtifactShare(token);
        sessions.update((list) => [
          imported.session,
          ...list.filter((session) => session.id !== imported.session.id),
        ]);
        searchQuery.set("");
        activeProjectId.set(null);
        showArchived.set(false);
        selectSession(imported.session.id);
        artifacts.set([imported.artifact]);
        canvasOpen.set(true);
        selectArtifact(imported.artifact);
        return true;
      }
      if (siteSlugFromInput(input)) {
        const imported = await remixSite(token);
        sessions.update((list) => [
          imported.session,
          ...list.filter((session) => session.id !== imported.session.id),
        ]);
        searchQuery.set("");
        activeProjectId.set(null);
        showArchived.set(false);
        selectSession(imported.session.id);
        artifacts.set([imported.artifact]);
        canvasOpen.set(true);
        selectArtifact(imported.artifact);
        statusText.set(`已 Remix 网站：${imported.artifact.title}`);
        return true;
      }
      if (projectShareTokenFromInput(input)) {
        const imported = await importProjectShare(token);
        projects.update((list) => [...list, imported]);
        activeProjectId.set(imported.id);
        searchQuery.set("");
        showArchived.set(false);
        await loadSessions();
        return true;
      }
      if (taskShareTokenFromInput(input)) {
        const imported = await importTaskShare(token);
        settingsOpen.set(false);
        toolPanel.set("tasks");
        statusText.set(`已导入定时任务“${imported.name}”`);
        return true;
      }
      const imported = await forkSessionShare(token);
      searchQuery.set("");
      activeProjectId.set(null);
      showArchived.set(false);
      await loadSessions();
      selectSession(imported.id);
      return true;
    } catch (error) {
      errorText.set(describeError(error));
      return false;
    }
  };

  const toggleArchived = (): void => {
    showArchived.update((value) => !value);
    searchQuery.set("");
    errorText.set(null);
    void loadSessions();
  };

  const selectProject = (projectId: string | null): void => {
    activeProjectId.set(projectId);
    void refreshActiveLocalProject(projectId);
    searchQuery.set("");
    errorText.set(null);
    void loadSessions();
  };

  const createProjectAction = async (
    name: string,
    instructions: string,
    visibility: "space" | "private",
    repositoryUrl: string | null,
    localPath: string | null,
  ): Promise<boolean> => {
    errorText.set(null);
    try {
      const created = await createProject({
        name,
        instructions: instructions.length > 0 ? instructions : undefined,
        repository_url: repositoryUrl,
        visibility,
      });
      projects.update((list) => [...list, created]);
      activeProjectId.set(created.id);
      const userId = activeAccountId();
      if (userId) {
        await saveLocalProjectWorkspace(
          created.id,
          userId,
          localPath,
        );
      }
      activeLocalProjectPath.set(localPath);
      searchQuery.set("");
      await loadSessions();
      return true;
    } catch (error) {
      errorText.set(describeError(error));
      return false;
    }
  };

  const updateProjectAction = async (
    id: string,
    name: string,
    instructions: string,
    visibility: "space" | "private",
    repositoryUrl: string | null,
    localPath: string | null,
  ): Promise<boolean> => {
    errorText.set(null);
    try {
      const updated = await updateProject(id, {
        name,
        instructions,
        repository_url: repositoryUrl,
        visibility,
      });
      projects.update((list) =>
        list.map((project) => (project.id === id ? { ...project, ...updated } : project)),
      );
      const userId = activeAccountId();
      if (userId) {
        await saveLocalProjectWorkspace(id, userId, localPath);
      }
      if (activeProjectId() === id) {
        activeLocalProjectPath.set(localPath);
      }
      return true;
    } catch (error) {
      errorText.set(describeError(error));
      return false;
    }
  };

  const deleteProjectAction = async (project: Project): Promise<boolean> => {
    const result = await AlertDialog.show({
      closeOnBackdropPress: true,
      title: "删除项目？",
      description: `“${project.name}” 删除后，其中的会话会保留并移到“全部项目”。`,
      actions: [
        { id: "cancel", label: "取消", role: "cancel" },
        { id: "delete", label: "删除", role: "destructive" },
      ],
    });
    if (result.action !== "delete") return false;
    errorText.set(null);
    try {
      if (projectMembersTarget()?.id === project.id) closeProjectMembers();
      await deleteProject(project.id);
      const userId = activeAccountId();
      if (userId) {
        await saveLocalProjectWorkspace(project.id, userId, null);
      }
      projects.update((list) => list.filter((item) => item.id !== project.id));
      if (activeProjectId() === project.id) {
        activeProjectId.set(null);
        activeLocalProjectPath.set(null);
      }
      searchQuery.set("");
      await loadSessions();
      return true;
    } catch (error) {
      errorText.set(describeError(error));
      return false;
    }
  };

  const toggleTool = (id: string): void => {
    updateMessage(id, (message) => ({
      ...message,
      collapsed: !(message.collapsed ?? true),
    }));
  };

  const showSidebar = (): boolean =>
    !narrow() ? !sidebarCollapsed() : section() === "sessions";
  const showMain = (): boolean => !narrow() || section() === "chat";
  const showMobileSettings = (): boolean => narrow() && section() === "settings";

  void (async () => {
    await ensureClientConfigLoaded();
    await refreshWorkspace();
  })();
  try {
    void activateExtensions(pluginExtensionApi).catch((error) =>
      console.warn("activate extensions failed:", describeError(error)),
    );
  } catch (error) {
    console.warn("activate extensions failed:", describeError(error));
  }
  void loadStoredModel();
  void loadStoredRunOptions();
  void refreshSystemNotificationPermission();
  let stopNotificationPress = (): void => {};
  try {
    stopNotificationPress = Notifications.on("press", (press) => {
      const notificationId = press.id.startsWith("lanting:")
        ? press.id.slice("lanting:".length)
        : press.id;
      const item = notifications().find((entry) => entry.id === notificationId);
      if (item?.link) {
        void markOneNotification(item.id);
        openNotificationLink(item.link);
      } else {
        notificationsOpen.set(true);
        void loadNotifications();
      }
    });
  } catch {
    stopNotificationPress = () => {};
  }
  const stopTokenListener = subscribeAuthToken(() => {
    statusText.set("登录成功");
    errorText.set(null);
    void refreshWorkspace();
  });
  const stopAuthCallbacks = watchOidcCallbacks((error) =>
    errorText.set(describeError(error)),
  );
  void completeWebOidcCallback().catch((error) =>
    errorText.set(describeError(error)),
  );

  cleanup(() => {
    stopTokenListener();
    stopAuthCallbacks();
    deltaBuffer?.clear();
    deltaBuffer = null;
    subscription?.close();
    subscription = null;
    dictation?.dispose();
    dictation = null;
    resetInlineDictation();
    speechStream?.dispose();
    speechStream = null;
    speechPlayer?.dispose();
    speechPlayer = null;
    if (groupPollTimer !== null) {
      clearTimeout(groupPollTimer);
      groupPollTimer = null;
    }
    stopNotificationPolling();
    stopNotificationPress();
    resetCollab();
  });

  const composerContextController: ComposerContextController = {
    agents,
    selectedAgentId,
    onSelectAgent: selectAgent,
    files: composerFiles,
    filesLoading: composerFilesLoading,
    filesError: composerFilesError,
    ensureFiles: ensureComposerFiles,
    collections: composerCollections,
    collectionsLoading: composerCollectionsLoading,
    collectionsError: composerCollectionsError,
    ensureCollections: ensureComposerCollections,
    selectedKnowledgeCollectionIds,
    onToggleKnowledgeCollection: toggleKnowledgeCollection,
    mcpServers,
    selectedMcpAccounts,
    onSelectMcpAccount: selectMcpAccount,
    attachedFileIds: () =>
      pendingAttachments().flatMap((attachment) =>
        attachment.type === "file" && attachment.fileId
          ? [attachment.fileId]
          : [],
      ),
    onAttachFile: attachLibraryFile,
  };

  return (
    <View class="flex-1 bg-background">
      <If when={needsAuth()}>
        <AccessGate
          mode={authGateMode()}
          onCancel={authGateMode() === "add-account" ? cancelAddAccount : undefined}
          onAuthenticated={
            authGateMode() === "add-account"
              ? finishAddAccount
              : async () => {
                  needsAuth.set(false);
                  await refreshWorkspace();
                }
          }
        />
      </If>
      <If when={!needsAuth()}>
      <View class="flex-1 bg-background">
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
      <If when={contextNotice()}>
        {(notice) => (
          <View class="border-b border-border bg-muted/60 px-4 py-1.5">
            <Text testID="context-compacted-notice" class="text-xs text-muted-foreground">
              {notice()}
            </Text>
          </View>
        )}
      </If>

      <View class="flex-1 flex-row">
        <If when={showSidebar()}>
          <SessionSidebar
            sessions={sessions}
            activeSessionId={activeRootId}
            projects={projects}
            activeProjectId={activeProjectId}
            activeLocalProjectPath={activeLocalProjectPath}
            showArchived={showArchived}
            accounts={accounts}
            activeAccountId={activeAccountId}
            narrow={narrow}
            onSelectSession={selectSession}
            onNewSession={() => {
              void newSession();
            }}
            onOpenSpace={() => {
              spaceInitialTab.set("pages");
              spaceOpen.set(true);
            }}
            onOpenTasks={() => {
              settingsOpen.set(false);
              toolPanel.set("tasks");
              if (narrow()) section.set("chat");
            }}
            onOpenLockedChats={() => lockedChatsOpen.set(true)}
            onImportShare={importSharedConversation}
            onRenameSession={renameSession}
            onTogglePin={togglePin}
            onToggleArchive={toggleArchive}
            onLockSession={lockSessionAction}
            onDeleteSession={confirmDeleteSession}
            onMoveSessions={moveSessionsAction}
            onOpenSearch={() => searchOpen.set(true)}
            onOpenSettings={() => {
              settingsInitialTab.set("credentials");
              settingsOpen.set(true);
            }}
            onLogout={() => {
              void logout();
            }}
            onSwitchAccount={(userId) => {
              void switchAccount(userId);
            }}
            onAddAccount={addAccount}
            onToggleArchived={toggleArchived}
            onSelectProject={selectProject}
            onCreateProject={createProjectAction}
            onUpdateProject={updateProjectAction}
            onShareProject={openProjectShareDialog}
            onManageProjectMembers={openProjectMembers}
            onDeleteProject={deleteProjectAction}
            hasMoreSessions={hasMoreSessions}
            loadingMoreSessions={loadingMoreSessions}
            onLoadMoreSessions={() => {
              void loadMoreSessions();
            }}
            onCloseSidebar={() => section.set("chat")}
          />
        </If>

        <If when={showMain()}>
          <View
            class="relative min-w-0 flex-1"
            style={{
              paddingRight:
                sessionInfoOpen() && !narrow() ? 320 : 0,
            }}
          >
            <TopBar
              spaces={spaces}
              activeSpace={activeSpace}
              unreadNotifications={() =>
                notifications().filter((item) => !item.read_at).length
              }
              narrow={narrow}
              sidebarVisible={showSidebar}
              summaryVisible={sessionInfoOpen}
              onToggleSummary={() =>
                sessionInfoOpen.update((open) => !open)
              }
              onToggleSidebar={() => {
                if (narrow()) {
                  section.set("sessions");
                } else {
                  sidebarCollapsed.update((value) => !value);
                }
              }}
              onSelectSpace={selectSpace}
              onOpenPulse={() => pulseOpen.set(true)}
              onOpenActivity={() => activityOpen.set(true)}
              onOpenNotifications={() => {
                notificationsOpen.set(true);
                void loadNotifications();
              }}
            />
            <If when={toolPanel() === "tasks"}>
              <View class="flex-1">
                <View class="h-14 flex-row items-center justify-between border-b border-border px-4">
                  <View class="gap-0.5">
                    <Text class="text-base font-semibold text-foreground">定时任务</Text>
                    <Text class="text-xs text-muted-foreground">
                      按计划自动运行提示词
                    </Text>
                  </View>
                  <Button
                    testID="tasks-back-chat"
                    onPress={() => toolPanel.set("chat")}
                    class="rounded-[8px] border border-border px-3 py-1.5 active:bg-muted"
                  >
                    <Text class="text-xs text-foreground">返回对话</Text>
                  </Button>
                </View>
                <TasksPanel />
              </View>
            </If>
            <If when={toolPanel() === "chat"}>
            <ChatPanel
              title={currentSessionTitle}
              messages={messages}
              hasMoreMessages={messageHasMore}
              loadingMoreMessages={messageLoadingMore}
              turns={sessionTurns}
              turnTotal={sessionTurnTotal}
              turnsHasMore={sessionTurnsHasMore}
              loadingTurns={sessionTurnsLoading}
              navigationKey={() =>
                `${activeSessionId() ?? "none"}:${branchPosition()}`
              }
              draft={draft}
              running={running}
              approvals={approvals}
              runTree={runTree}
              models={models}
              selectedModel={selectedModel}
              fallbackModel={workspaceDefaultModel}
              reasoningEffort={reasoningEffort}
              permissionMode={permissionMode}
              activeGoal={activeGoal}
              onOpenPlanGoal={() => {
                void loadPlanGoals();
                planGoalOpen.set(true);
              }}
              pluginCommands={() => [
                ...workspacePluginCommands(teamPlugins()),
                ...extensionCommands(),
              ]}
              pendingAttachments={pendingAttachments}
              queuedMessages={queuedMessages}
              feedback={feedback}
              prediction={prediction}
              narrow={narrow}
              groupChat={() =>
                Boolean(sessions().find((session) => session.id === activeSessionId())?.group_chat)
              }
              participants={sessionParticipants}
              readCursors={sessionReadCursors}
              composerContext={composerContextController}
              agent={() =>
                agents().find((item) => item.id === selectedAgentId()) ?? null
              }
              branchCount={branchFamily().length}
              branchIndex={branchPosition()}
              onBranchPrev={() => switchBranch(-1)}
              onBranchNext={() => switchBranch(1)}
              onLoadMoreMessages={() => {
                void loadOlderMessages();
              }}
              onLoadMoreTurns={loadOlderSessionTurns}
              onLoadMessagesThrough={loadMessagesThrough}
              onLoadSessionStart={loadAllOlderMessages}
              onDraftChange={updateComposerDraft}
              onSelectModel={selectModel}
              onSelectReasoning={selectReasoning}
              onSelectPermission={selectPermissionMode}
              onUsePluginCommand={(command) => {
                updateDraft(command.prompt);
                statusText.set(`已填入插件命令：${command.title}`);
              }}
              onAcceptPrediction={acceptPrediction}
              onRemoveQueued={removeQueuedMessage}
              onResumeQueue={() => {
                void dispatchQueuedMessage();
              }}
              onSend={() => {
                void send("chat");
              }}
              onSendSearch={() => {
                void send("search");
              }}
              onSendStudy={() => {
                void send("study");
              }}
              onSendCode={() => {
                void send("code");
              }}
              onSendShopping={() => {
                void send("shopping");
              }}
              onSendPlan={() => {
                void send("plan");
              }}
              onSendGoal={() => {
                void send("goal");
              }}
              onSendImage={() => {
                void send("image");
              }}
              onSendEditImage={() => {
                void send("edit");
              }}
              onSendVideo={() => {
                void send("video");
              }}
              onStop={stop}
              onToggleTool={toggleTool}
              onDecideApproval={(id, decision) => {
                void decideRunApproval(id, decision);
              }}
              onExport={openExport}
              onShare={openShareDialog}
              onOpenCanvas={openCanvas}
              onPickFiles={() => {
                void pickTextFiles();
              }}
              onPickImages={() => {
                void pickImages();
              }}
              onPickAudio={() => {
                void pickAudio();
              }}
              onPickVideo={() => {
                void pickVideo();
              }}
              onRemoveAttachment={removePendingAttachment}
              onCopyMessage={(message) => {
                void copyMessage(message);
              }}
              onEditMessage={(message) => {
                if (!message.messageId) return;
                editMessage.set(message);
                editDraft.set(message.text);
              }}
              onRegenerate={regenerateMessage}
              onFeedback={(message, rating) => {
                void toggleMessageFeedback(message, rating);
              }}
              onSaveArtifact={(message) => {
                void saveMessageAsArtifact(message);
              }}
              onDownloadFile={(fileId, name) => {
                void downloadUserFile(fileId, name);
              }}
              onSpeakMessage={speakMessage}
              onToggleVoice={toggleVoice}
              onOpenMcpAccounts={() => {
                mcpAccountsOpen.set(true);
                void loadMcpServers();
              }}
              dictationActive={composerDictationActive}
              dictationStarting={composerDictationStarting}
              dictationStopping={composerDictationStopping}
              dictationError={composerDictationError}
              onToggleDictation={() => {
                void toggleInlineDictation();
              }}
              onCancelDictation={() => cancelInlineDictation(true)}
              onOpenPrompts={openPromptLibrary}
            />
            </If>
            <If when={sessionInfoOpen()}>
              <SessionInfoPanel
                open={sessionInfoOpen}
                narrow={narrow}
                sessionId={activeSessionId}
                sessionTitle={currentSessionTitle}
                messages={messages}
                plans={plans}
                goals={goals}
                onClose={() => sessionInfoOpen.set(false)}
                onOpenPlanGoal={() => {
                  void loadPlanGoals();
                  planGoalOpen.set(true);
                }}
                onOpenArtifact={openArtifactFromSpace}
              />
            </If>
          </View>
        </If>

        <If when={showMobileSettings()}>
          <View class="flex-1">
            <SettingsPanel
              initialTab={settingsInitialTab()}
              accounts={accounts}
              activeAccountId={activeAccountId}
              onSwitchAccount={(userId) => {
                void switchAccount(userId);
              }}
              onAddAccount={addAccount}
              experimental={experimental()}
              canReadAudit={isAdmin()}
              canManageCredentials={isAdmin()}
              canImport={canImport()}
              activeProjectId={activeProjectId()}
              onProfileUpdated={() => void refreshWorkspace()}
              onWorkspaceDefaultsChanged={(model) =>
                workspaceDefaultModel.set(model)
              }
              onLockedChatPinChanged={() => {
                lockedSessions.set([]);
                void loadSessions();
              }}
              onOpenSession={(sessionId) => {
                settingsOpen.set(false);
                selectSession(sessionId);
              }}
              onLogout={() => void logout()}
              onServerChanged={() => void logout()}
              onPluginsChanged={() => void loadMcpServers()}
              onModelsChanged={() => {
                void loadModels();
              }}
            />
          </View>
        </If>
      </View>

      <If when={settingsOpen()}>
        <Dialog closeOnBackdropPress={true}
          testID="settings-dialog"
          open={true}
          onOpenChange={({ open }) => {
            if (!open) settingsOpen.set(false);
          }}
          animation="fade"
          backdropClass="bg-black/30"
          accessibilityLabel="设置"
          class="m-auto max-w-[920px] overflow-hidden rounded-2xl bg-background"
        >
          <View
            style={{
              width: narrow() ? windowSize().width - 24 : 920,
              height: narrow() ? 620 : 600,
            }}
          >
            <SettingsPanel
              initialTab={settingsInitialTab()}
              accounts={accounts}
              activeAccountId={activeAccountId}
              onSwitchAccount={(userId) => {
                void switchAccount(userId);
              }}
              onAddAccount={addAccount}
              experimental={experimental()}
              canReadAudit={isAdmin()}
              canManageCredentials={isAdmin()}
              canImport={canImport()}
              activeProjectId={activeProjectId()}
              onProfileUpdated={() => void refreshWorkspace()}
              onWorkspaceDefaultsChanged={(model) =>
                workspaceDefaultModel.set(model)
              }
              onLockedChatPinChanged={() => {
                lockedSessions.set([]);
                void loadSessions();
              }}
              onOpenSession={(sessionId) => {
                settingsOpen.set(false);
                selectSession(sessionId);
              }}
              onLogout={() => {
                void logout();
              }}
              onServerChanged={() => {
                void logout();
              }}
              onPluginsChanged={() => {
                void loadMcpServers();
              }}
              onModelsChanged={() => {
                void loadModels();
              }}
              onClose={() => settingsOpen.set(false)}
            />
          </View>
        </Dialog>
      </If>

      <If when={planGoalOpen()}>
        <Dialog
          closeOnBackdropPress={true}
          testID="plan-goal-dialog"
          open={true}
          onOpenChange={({ open }) => {
            if (!open) planGoalOpen.set(false);
          }}
          animation="fade"
          backdropClass="bg-black/30"
          accessibilityLabel="计划与目标"
          class="m-auto overflow-hidden rounded-xl bg-background"
        >
          <View
            style={{
              width: narrow() ? windowSize().width - 24 : 720,
              height: narrow() ? 680 : 680,
            }}
          >
            <PlanGoalPanel
              plans={plans}
              goals={goals}
              runOptions={(): GoalRunOptions => ({
                model: selectedModel(),
                agentId: selectedAgentId(),
                reasoningEffort: selectedReasoningEffort(),
                permissionMode: permissionMode(),
                mcpAccounts: selectedMcpAccountOverrides(),
                knowledgeCollectionIds: selectedKnowledgeCollectionIds(),
                maxSteps: maxToolSteps(),
                workspaceRoot: activeLocalProjectPath(),
              })}
              onRefresh={() => loadPlanGoals()}
              onStarted={(goal) => {
                goals.update((rows) => [
                  goal,
                  ...rows.filter((row) => row.id !== goal.id),
                ]);
              }}
              onClose={() => planGoalOpen.set(false)}
            />
          </View>
        </Dialog>
      </If>

      <If when={exportOpen()}>
        <Dialog closeOnBackdropPress={true}
          testID="export-dialog"
          open={true}
          onOpenChange={({ open }) => {
            if (!open) exportOpen.set(false);
          }}
          animation="fade"
          backdropClass="bg-black/30"
          accessibilityLabel="导出会话"
          class="m-auto w-[640px] gap-2 rounded-(--radius) bg-background p-4"
        >
          <View class="gap-2">
            <View class="flex-row items-center justify-between">
              <Text class="text-base font-semibold text-foreground">导出会话</Text>
              <Button
                testID="export-close"
                onPress={() => exportOpen.set(false)}
                class="rounded-(--radius) border border-border px-2 py-1 active:bg-muted"
              >
                <Text class="text-sm text-foreground">关闭</Text>
              </Button>
            </View>
            <View class="flex-row items-center gap-2">
              <Button
                testID="export-format-markdown"
                onPress={() => {
                  void loadExport("markdown");
                }}
                class={
                  exportFormat() === "markdown"
                    ? "rounded-(--radius) bg-primary/10 px-3 py-1 active:bg-primary/20"
                    : "rounded-(--radius) px-3 py-1 active:bg-muted"
                }
              >
                <Text class="text-sm text-foreground">Markdown</Text>
              </Button>
              <Button
                testID="export-format-json"
                onPress={() => {
                  void loadExport("json");
                }}
                class={
                  exportFormat() === "json"
                    ? "rounded-(--radius) bg-primary/10 px-3 py-1 active:bg-primary/20"
                    : "rounded-(--radius) px-3 py-1 active:bg-muted"
                }
              >
                <Text class="text-sm text-foreground">JSON</Text>
              </Button>
            </View>
            <Scroll style={{ height: 320 }}>
              <TextView
                markdown={exportPreview()}
                selectable
                class="text-sm text-foreground"
              />
            </Scroll>
            <View class="flex-row items-center justify-between gap-2">
              <Text testID="export-message" class="flex-1 text-xs text-muted-foreground">
                {exportBusy() ? "正在生成…" : exportMessage() ?? ""}
              </Text>
              <Button
                testID="export-copy"
                disabled={!exportText() || exportBusy()}
                onPress={() => {
                  void copyExport();
                }}
                class="rounded-(--radius) bg-primary px-3 py-1.5 active:bg-primary/90 disabled:opacity-50"
              >
                <Text class="text-sm text-primary-foreground">复制</Text>
              </Button>
            </View>
          </View>
        </Dialog>
      </If>

      <If when={editMessage()}>
        <Dialog closeOnBackdropPress={true}
          testID="edit-message-dialog"
          open={true}
          onOpenChange={({ open }) => {
            if (!open) editMessage.set(null);
          }}
          animation="fade"
          backdropClass="bg-black/30"
          accessibilityLabel="编辑消息"
          class="m-auto w-[640px] gap-3 rounded-(--radius) bg-background p-4"
        >
          <Text class="text-base font-semibold text-foreground">编辑消息并创建分支</Text>
          <Text class="text-xs text-muted-foreground">
            原会话保持不变，新分支将从这条消息之前继续。
          </Text>
          <View style={{ height: 180 }}>
            <Editor
              testID="edit-message-input"
              value={editDraft()}
              onChange={({ value }) => editDraft.set(value)}
              language="markdown"
              lineNumbers={false}
              softWrap
              autoFocus
              style={{ flex: 1 }}
            />
          </View>
          <View class="flex-row items-center justify-end gap-2">
            <Button
              testID="edit-message-cancel"
              onPress={() => editMessage.set(null)}
              class="rounded-(--radius) border border-border px-3 py-1.5 active:bg-muted"
            >
              <Text class="text-sm text-foreground">取消</Text>
            </Button>
            <Button
              testID="edit-message-save"
              disabled={editBusy() || editDraft().trim().length === 0}
              onPress={() => {
                void saveEditedMessage();
              }}
              class="rounded-(--radius) bg-primary px-3 py-1.5 active:bg-primary/90 disabled:opacity-50"
            >
              <Text class="text-sm text-primary-foreground">
                {editBusy() ? "生成中…" : "保存并重新生成"}
              </Text>
            </Button>
          </View>
        </Dialog>
      </If>

      <If when={shareOpen()}>
        <Dialog closeOnBackdropPress={true}
          testID="share-dialog"
          open={true}
          onOpenChange={({ open }) => {
            if (!open) shareOpen.set(false);
          }}
          animation="fade"
          backdropClass="bg-black/30"
          accessibilityLabel="分享会话"
          class="m-auto w-[560px] gap-3 rounded-(--radius) bg-background p-4"
        >
          <View class="flex-row items-center justify-between">
            <Text class="text-base font-semibold text-foreground">分享只读链接</Text>
            <Button
              testID="share-close"
              onPress={() => shareOpen.set(false)}
              class="rounded-(--radius) border border-border px-2 py-1 active:bg-muted"
            >
              <Text class="text-sm text-foreground">关闭</Text>
            </Button>
          </View>
          <Text class="text-xs text-muted-foreground">
            公开页面只包含用户与助手文本，不包含工具调用、推理或账号信息。
          </Text>
          <Button
            testID="share-create"
            disabled={shareBusy()}
            onPress={() => {
              void createShareLink();
            }}
            class="items-center rounded-(--radius) bg-primary px-3 py-2 active:bg-primary/90 disabled:opacity-50"
          >
            <Text class="text-sm text-primary-foreground">
              {shareBusy() ? "正在生成…" : "生成新链接"}
            </Text>
          </Button>
          <If when={shareUrl()}>
            {(url) => (
              <View class="gap-2 rounded-(--radius) border border-primary/30 bg-primary/5 p-2">
                <TextView
                  markdown={url() ?? ""}
                  selectable
                  class="text-xs text-foreground"
                />
                <Button
                  testID="share-copy"
                  onPress={() => {
                    void copyShareLink();
                  }}
                  class="self-start rounded-(--radius) border border-border bg-background px-2 py-1 active:bg-muted"
                >
                  <Text class="text-xs text-foreground">复制链接</Text>
                </Button>
              </View>
            )}
          </If>
          <If when={shares().length > 0}>
            <Scroll style={{ maxHeight: 180 }} contentStyle={{ gap: 6 }}>
              <Each of={shares()} key={(share) => share.id}>
                {(share) => (
                  <View
                    testID={`share-row-${share().id}`}
                    class="flex-row items-center justify-between gap-2 rounded-(--radius) border border-border px-2 py-1.5"
                  >
                    <View class="flex-1">
                      <Text class="text-xs text-foreground" style={{ numberOfLines: 1 }}>
                        {share().revoked_at ? "已撤销" : "有效链接"} · {share().id}
                      </Text>
                    </View>
                    <If when={!share().revoked_at}>
                      <Button
                        testID={`share-revoke-${share().id}`}
                        onPress={() => {
                          void revokeShare(share());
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
          <If when={shareMessage()}>
            {(message) => (
              <Text testID="share-message" class="text-xs text-muted-foreground">
                {message()}
              </Text>
            )}
          </If>
        </Dialog>
      </If>

      <If when={projectShareOpen()}>
        <Dialog closeOnBackdropPress={true}
          testID="project-share-dialog"
          open={true}
          onOpenChange={({ open }) => {
            if (!open) closeProjectShareDialog();
          }}
          animation="fade"
          backdropClass="bg-black/30"
          accessibilityLabel="分享项目"
          class="m-auto w-[560px] gap-3 rounded-(--radius) bg-background p-4"
        >
          <View class="flex-row items-center justify-between">
            <Text class="text-base font-semibold text-foreground">
              分享项目 · {projectShareTarget()?.name ?? ""}
            </Text>
            <Button
              testID="project-share-close"
              onPress={closeProjectShareDialog}
              class="rounded-(--radius) border border-border px-2 py-1 active:bg-muted"
            >
              <Text class="text-sm text-foreground">关闭</Text>
            </Button>
          </View>
          <Text class="text-xs text-muted-foreground">
            公开页面包含项目指令、默认模型、会话标题和文件名，不包含消息正文、文件内容或成员信息。
          </Text>
          <Button
            testID="project-share-create"
            disabled={projectShareBusy() || !projectShareTarget()}
            onPress={() => {
              void createProjectShareLink();
            }}
            class="items-center rounded-(--radius) bg-primary px-3 py-2 active:bg-primary/90 disabled:opacity-50"
          >
            <Text class="text-sm text-primary-foreground">
              {projectShareBusy() ? "正在生成…" : "生成新链接"}
            </Text>
          </Button>
          <If when={projectShareUrl()}>
            {(url) => (
              <View class="gap-2 rounded-(--radius) border border-primary/30 bg-primary/5 p-2">
                <TextView
                  testID="project-share-link"
                  markdown={url() ?? ""}
                  selectable
                  class="text-xs text-foreground"
                />
                <Button
                  testID="project-share-copy"
                  onPress={() => {
                    void copyProjectShareLink();
                  }}
                  class="self-start rounded-(--radius) border border-border bg-background px-2 py-1 active:bg-muted"
                >
                  <Text class="text-xs text-foreground">复制链接</Text>
                </Button>
              </View>
            )}
          </If>
          <If when={projectShares().length > 0}>
            <Scroll style={{ maxHeight: 180 }} contentStyle={{ gap: 6 }}>
              <Each of={projectShares()} key={(share) => share.id}>
                {(share) => (
                  <View
                    testID={`project-share-row-${share().id}`}
                    class="flex-row items-center justify-between gap-2 rounded-(--radius) border border-border px-2 py-1.5"
                  >
                    <View class="flex-1">
                      <Text class="text-xs text-foreground" style={{ numberOfLines: 1 }}>
                        {share().revoked_at
                          ? "已撤销"
                          : share().expires_at
                            ? `有效期至 ${share().expires_at}`
                            : "长期有效"}{" "}
                        · {share().id}
                      </Text>
                    </View>
                    <If when={!share().revoked_at}>
                      <Button
                        testID={`project-share-revoke-${share().id}`}
                        onPress={() => {
                          void revokeProjectShareLink(share());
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
          <If when={projectShareMessage()}>
            {(message) => (
              <Text testID="project-share-message" class="text-xs text-muted-foreground">
                {message()}
              </Text>
            )}
          </If>
        </Dialog>
      </If>

      <If when={projectMembersOpen()}>
        <Dialog closeOnBackdropPress={true}
          testID="project-members-dialog"
          open={true}
          onOpenChange={({ open }) => {
            if (!open) closeProjectMembers();
          }}
          animation="fade"
          backdropClass="bg-black/30"
          accessibilityLabel="项目成员"
          class="m-auto w-[620px] gap-3 rounded-(--radius) bg-background p-4"
          style={{ maxWidth: "95%" }}
        >
          <View class="flex-row items-center justify-between">
            <Text class="text-base font-semibold text-foreground">
              项目成员 · {projectMembersTarget()?.name ?? ""}
            </Text>
            <Button
              testID="project-members-close"
              onPress={closeProjectMembers}
              class="rounded-(--radius) border border-border px-2 py-1 active:bg-muted"
            >
              <Text class="text-sm text-foreground">关闭</Text>
            </Button>
          </View>
          <Text class="text-xs text-muted-foreground">
            私有项目仅所有者和协作者可见；只有项目所有者可以添加、改权或移除成员。
          </Text>

          <Scroll style={{ maxHeight: 220 }} contentStyle={{ gap: 6 }}>
            <Each of={projectMembers()} key={(member) => member.user_id}>
              {(member) => (
                <View
                  testID={`project-member-row-${member().user_id}`}
                  class="flex-row items-center gap-2 rounded-(--radius) border border-border p-2"
                >
                  <View class="flex-1">
                    <Text class="text-sm text-foreground">
                      {member().display_name || member().email}
                    </Text>
                    <Text class="text-xs text-muted-foreground">{member().email}</Text>
                  </View>
                  <If
                    when={member().role === "owner"}
                    else={
                      <View class="flex-row items-center gap-2">
                        <Select
                          testID={`project-member-role-${member().user_id}`}
                          items={[
                            { value: "editor", title: "可编辑" },
                            { value: "viewer", title: "只读" },
                          ]}
                          value={member().role}
                          onChange={({ value }) => {
                            if (value === "editor" || value === "viewer") {
                              void changeProjectMemberRole(member(), value);
                            }
                          }}
                          accessibilityLabel="协作者权限"
                          popupClass="rounded-(--radius) border border-border bg-popover p-1 shadow-md"
                          backdropClass="bg-black/30"
                          itemClass="rounded-(--radius) px-2 py-1.5 text-sm text-popover-foreground focus:bg-accent selected:font-medium"
                          trigger={
                            <View class="flex-row items-center gap-1 rounded-(--radius) border border-input bg-background px-2 py-1.5">
                              <Text class="text-xs text-foreground">
                                {member().role === "editor" ? "可编辑" : "只读"}
                              </Text>
                              <Text class="text-xs text-muted-foreground">▾</Text>
                            </View>
                          }
                        />
                        <Button
                          testID={`project-member-remove-${member().user_id}`}
                          disabled={projectMembersBusy()}
                          onPress={() => {
                            void removeProjectMemberAction(member());
                          }}
                          class="rounded-(--radius) px-2 py-1 active:bg-destructive/10 disabled:opacity-50"
                        >
                          <Text class="text-xs text-destructive">移除</Text>
                        </Button>
                      </View>
                    }
                  >
                    <Text class="text-xs text-primary">所有者</Text>
                  </If>
                </View>
              )}
            </Each>
          </Scroll>

          <View class="gap-2 border-t border-border pt-3">
            <View class="flex-row items-center gap-2">
              <Text class="flex-1 text-sm font-medium text-foreground">添加协作者</Text>
              <Select
                testID="project-member-add-role"
                items={[
                  { value: "editor", title: "可编辑" },
                  { value: "viewer", title: "只读" },
                ]}
                value={projectMemberRole()}
                onChange={({ value }) =>
                  projectMemberRole.set(value === "viewer" ? "viewer" : "editor")
                }
                accessibilityLabel="新协作者权限"
                popupClass="rounded-(--radius) border border-border bg-popover p-1 shadow-md"
                backdropClass="bg-black/30"
                itemClass="rounded-(--radius) px-2 py-1.5 text-sm text-popover-foreground focus:bg-accent selected:font-medium"
                trigger={
                  <View class="flex-row items-center gap-1 rounded-(--radius) border border-input bg-background px-2 py-1.5">
                    <Text class="text-xs text-foreground">
                      {projectMemberRole() === "editor" ? "可编辑" : "只读"}
                    </Text>
                    <Text class="text-xs text-muted-foreground">▾</Text>
                  </View>
                }
              />
            </View>
            <If when={projectMemberCandidates().length > 0}>
              <Scroll style={{ maxHeight: 170 }} contentStyle={{ gap: 6 }}>
                <Each
                  of={projectMemberCandidates()}
                  key={(member) => member.user_id}
                >
                  {(member) => (
                    <View class="flex-row items-center gap-2 rounded-(--radius) border border-border p-2">
                      <View class="flex-1">
                        <Text class="text-sm text-foreground">
                          {member().display_name || member().email}
                        </Text>
                        <Text class="text-xs text-muted-foreground">{member().email}</Text>
                      </View>
                      <Button
                        testID={`project-member-add-${member().user_id}`}
                        disabled={projectMembersBusy()}
                        onPress={() => {
                          void addProjectMember(member());
                        }}
                        class="rounded-(--radius) border border-border px-2 py-1 active:bg-muted disabled:opacity-50"
                      >
                        <Text class="text-xs text-foreground">添加</Text>
                      </Button>
                    </View>
                  )}
                </Each>
              </Scroll>
            </If>
            <If
              when={
                !projectMembersBusy() &&
                projectMemberCandidates().length === 0
              }
            >
              <Text class="text-xs text-muted-foreground">空间成员均已加入</Text>
            </If>
          </View>

          <If when={projectMembersBusy()}>
            <Text class="text-xs text-muted-foreground">正在更新…</Text>
          </If>
          <If when={projectMembersMessage()}>
            {(message) => (
              <Text testID="project-members-message" class="text-xs text-destructive">
                {message()}
              </Text>
            )}
          </If>
        </Dialog>
      </If>

      <If when={canvasOpen()}>
        <Dialog closeOnBackdropPress={true}
          testID="canvas-dialog"
          open={true}
          onOpenChange={({ open }) => {
            if (!open) closeCanvas();
          }}
          animation="fade"
          backdropClass="bg-black/30"
          accessibilityLabel="画布"
          class="m-auto w-[820px] gap-3 rounded-(--radius) bg-background p-4"
          style={{ maxWidth: "95%" }}
        >
          <View class="flex-row items-center justify-between">
            <Text class="text-base font-semibold text-foreground">画布</Text>
            <Button
              testID="canvas-close"
              onPress={closeCanvas}
              class="rounded-(--radius) border border-border px-2 py-1 active:bg-muted"
            >
              <Text class="text-sm text-foreground">关闭</Text>
            </Button>
          </View>

          <If when={Boolean(activeArtifactId())}>
            <View class="flex-row flex-wrap items-center gap-2">
              <Text testID="collab-status" class="text-xs text-muted-foreground">
                {collabStatus() ?? "实时协作未连接"}
              </Text>
              <Each
                of={collabParticipants()}
                key={(participant) => participant.client_id}
              >
                {(participant) => (
                  <View class="flex-row items-center gap-1 rounded-(--radius) bg-muted/40 px-1.5 py-0.5">
                    <View
                      style={{
                        width: 8,
                        height: 8,
                        borderRadius: 4,
                        backgroundColor: participant().color,
                      }}
                    />
                    <Text class="text-[11px] text-foreground">
                      {participant().name}
                      {participant().can_write ? "" : "（只读）"}
                    </Text>
                  </View>
                )}
              </Each>
            </View>
          </If>

          <Scroll
            horizontal
            scrollbar={false}
            style={{ flexGrow: 0 }}
            contentStyle={{ gap: 6, paddingVertical: 2 }}
          >
            <Button
              testID="artifact-new"
              onPress={newArtifactDraft}
              class="rounded-(--radius) border border-border px-2 py-1 active:bg-muted"
            >
              <Text class="text-xs text-foreground">新建</Text>
            </Button>
            <Each of={artifacts()} key={(artifact) => artifact.id}>
              {(artifact) => (
                <Button
                  testID={`artifact-tab-${artifact().id}`}
                  onPress={() => selectArtifact(artifact())}
                  class={
                    artifact().id === activeArtifactId()
                      ? "rounded-(--radius) bg-primary/10 px-2 py-1 active:bg-primary/20"
                      : "rounded-(--radius) border border-border px-2 py-1 active:bg-muted"
                  }
                >
                  <Text class="text-xs text-foreground">
                    {artifact().title} · v{artifact().version}
                  </Text>
                </Button>
              )}
            </Each>
          </Scroll>

          <View class="flex-row items-center gap-2">
            <Input
              testID="artifact-title-input"
              value={artifactTitle()}
              onChange={({ value }) => {
                artifactTitle.set(value);
                queueCollabEdit();
              }}
              placeholder="画布标题"
              style={{
                flex: 1,
                paddingHorizontal: 10,
                paddingVertical: 8,
                borderWidth: 1,
                borderColor: token("input"),
                borderRadius: 8,
              }}
            />
            <If
              when={!activeArtifactId()}
              else={
                <View class="rounded-(--radius) border border-border px-2 py-2">
                  <Text testID="artifact-kind-label" class="text-xs text-muted-foreground">
                    {artifactKindLabel(artifactKind())}
                  </Text>
                </View>
              }
            >
              <View class="w-36">
                <Select
                  testID="artifact-kind-select"
                  items={[
                    { value: "auto", title: "自动" },
                    { value: "document", title: "文档" },
                    { value: "code", title: "代码" },
                    { value: "presentation", title: "演示文稿" },
                  ]}
                  value={artifactKind()}
                  onChange={({ value }) => {
                    if (
                      value === "auto" ||
                      value === "document" ||
                      value === "code" ||
                      value === "presentation"
                    ) {
                      artifactKind.set(value);
                      if (value === "presentation") artifactLanguage.set("slides");
                      else if (artifactLanguage() === "slides") {
                        artifactLanguage.set(value === "code" ? "rust" : "markdown");
                      }
                    }
                  }}
                  accessibilityLabel="画布类型"
                  popupClass="rounded-(--radius) border border-border bg-popover p-1 shadow-md"
                  backdropClass="bg-black/30"
                  itemClass="rounded-(--radius) px-2 py-1.5 text-sm text-popover-foreground focus:bg-accent selected:font-medium"
                  trigger={
                    <View class="flex-row items-center justify-between gap-2 rounded-(--radius) border border-input bg-background px-2 py-2 active:bg-accent">
                      <Text class="text-xs text-foreground" style={{ numberOfLines: 1 }}>
                        {artifactKindLabel(artifactKind())}
                      </Text>
                      <Text class="text-xs text-muted-foreground">▾</Text>
                    </View>
                  }
                />
              </View>
            </If>
            <Input
              testID="artifact-language-input"
              value={artifactLanguage()}
              onChange={({ value }) => {
                artifactLanguage.set(value);
                queueCollabEdit();
              }}
              placeholder="markdown / rust / tsx"
              autoCapitalize="none"
              autoCorrect={false}
              style={{
                width: 170,
                paddingHorizontal: 10,
                paddingVertical: 8,
                borderWidth: 1,
                borderColor: token("input"),
                borderRadius: 8,
              }}
            />
          </View>

          <If
            when={artifactKind() === "presentation"}
            else={
              <View
                class="overflow-hidden rounded-(--radius) border border-border"
                style={{ height: artifactCommentsOpen() ? 240 : 320 }}
              >
                <Editor
                  testID="artifact-editor"
                  value={artifactContent()}
                  onChange={({ value }) => {
                    artifactContent.set(value);
                    queueCollabEdit();
                  }}
                  onSelectionChange={({ selections }) => {
                    const head = selections[selections.length - 1]?.head;
                    if (head) sendCollabPresence({ line: head.line, column: head.column });
                  }}
                  decorations={collabDecorations()}
                  readOnly={collabConnected() && !collabCanWrite()}
                  language={artifactLanguage() || "markdown"}
                  softWrap
                  lineNumbers={false}
                  style={{ flex: 1 }}
                />
              </View>
            }
          >
            <View
              testID="presentation-editor"
              class="gap-2 rounded-(--radius) border border-border p-2"
              style={{ height: artifactCommentsOpen() ? 240 : 320 }}
            >
              <View class="flex-row items-center justify-between gap-2">
                <Text testID="slide-counter" class="text-xs font-medium text-foreground">
                  幻灯片 {slideIndex() + 1}/{slides().length}
                </Text>
                <View class="flex-row items-center gap-1">
                  <Button
                    testID="slide-prev"
                    disabled={slideIndex() <= 0}
                    onPress={() => selectedSlideIndex.set(Math.max(0, slideIndex() - 1))}
                    class="rounded-(--radius) border border-border px-2 py-1 active:bg-muted disabled:opacity-50"
                  >
                    <Text class="text-xs text-foreground">‹</Text>
                  </Button>
                  <Button
                    testID="slide-next"
                    disabled={slideIndex() >= slides().length - 1}
                    onPress={() =>
                      selectedSlideIndex.set(
                        Math.min(slides().length - 1, slideIndex() + 1),
                      )
                    }
                    class="rounded-(--radius) border border-border px-2 py-1 active:bg-muted disabled:opacity-50"
                  >
                    <Text class="text-xs text-foreground">›</Text>
                  </Button>
                  <Button
                    testID="slide-add"
                    onPress={addSlide}
                    class="rounded-(--radius) bg-primary/10 px-2 py-1 active:bg-primary/20"
                  >
                    <Text class="text-xs text-primary">添加幻灯片</Text>
                  </Button>
                  <Button
                    testID="slide-remove"
                    onPress={removeSlide}
                    class="rounded-(--radius) px-2 py-1 active:bg-destructive/10"
                  >
                    <Text class="text-xs text-destructive">删除</Text>
                  </Button>
                </View>
              </View>
              <View class="flex-1 gap-2 rounded-(--radius) bg-background p-3">
                <Input
                  testID="slide-title-input"
                  value={currentSlide().title}
                  onChange={({ value }) => updateSlide("title", value)}
                  placeholder="幻灯片标题"
                  style={{
                    paddingHorizontal: 10,
                    paddingVertical: 8,
                    borderWidth: 1,
                    borderColor: token("input"),
                    borderRadius: 8,
                  }}
                />
                <Input
                  testID="slide-body-input"
                  value={currentSlide().body}
                  onChange={({ value }) => updateSlide("body", value)}
                  placeholder="幻灯片正文"
                  multiline
                  style={{
                    flex: 1,
                    paddingHorizontal: 10,
                    paddingVertical: 8,
                    borderWidth: 1,
                    borderColor: token("input"),
                    borderRadius: 8,
                  }}
                />
              </View>
            </View>
          </If>

          <If when={artifactCommentsOpen() && Boolean(activeArtifactId())}>
            <View
              testID="artifact-comments-panel"
              class="gap-2 rounded-(--radius) border border-border bg-muted/10 p-2"
            >
              <View class="flex-row items-center justify-between gap-2">
                <Text class="text-xs font-medium text-foreground">
                  评论 · {artifactComments().length}
                </Text>
                <Text class="text-[11px] text-muted-foreground">
                  @ChatGPT 可请求修改
                </Text>
              </View>
              <If when={artifactComments().length === 0}>
                <Text testID="artifact-comments-empty" class="text-xs text-muted-foreground">
                  还没有评论
                </Text>
              </If>
              <Scroll style={{ maxHeight: 150 }} contentStyle={{ gap: 6 }}>
                <Each of={artifactComments()} key={(comment) => comment.id}>
                  {(comment) => (
                    <View
                      testID={`artifact-comment-${comment().id}`}
                      class={
                        comment().resolved
                          ? "gap-1 rounded-(--radius) border border-border bg-background p-2 opacity-60"
                          : "gap-1 rounded-(--radius) border border-border bg-background p-2"
                      }
                    >
                      <View class="flex-row items-center justify-between gap-2">
                        <Text class="text-[11px] font-medium text-foreground">
                          {comment().author_name}
                          {comment().resolved ? " · 已解决" : ""}
                        </Text>
                        <View class="flex-row items-center gap-1">
                          <Button
                            testID={`artifact-comment-resolve-${comment().id}`}
                            onPress={() => {
                              void resolveArtifactCommentAction(
                                comment(),
                                !comment().resolved,
                              );
                            }}
                            class="rounded-(--radius) px-1.5 py-0.5 active:bg-muted"
                          >
                            <Text class="text-[11px] text-primary">
                              {comment().resolved ? "重开" : "解决"}
                            </Text>
                          </Button>
                          <Button
                            testID={`artifact-comment-delete-${comment().id}`}
                            onPress={() => {
                              void removeArtifactComment(comment());
                            }}
                            class="rounded-(--radius) px-1.5 py-0.5 active:bg-muted"
                          >
                            <Text class="text-[11px] text-destructive">删除</Text>
                          </Button>
                        </View>
                      </View>
                      <Text class="text-xs text-foreground">{comment().body}</Text>
                    </View>
                  )}
                </Each>
              </Scroll>
              <View class="flex-row items-center gap-2">
                <Input
                  testID="artifact-comment-input"
                  value={artifactCommentBody()}
                  onChange={({ value }) => artifactCommentBody.set(value)}
                  onSubmit={() => {
                    void addArtifactComment();
                  }}
                  placeholder="@ChatGPT 可请求修改画布"
                  style={{
                    flex: 1,
                    paddingHorizontal: 10,
                    paddingVertical: 8,
                    borderWidth: 1,
                    borderColor: token("input"),
                    borderRadius: 8,
                  }}
                />
                <Button
                  testID="artifact-comment-send"
                  disabled={artifactCommentBusy() || !artifactCommentBody().trim()}
                  onPress={() => {
                    void addArtifactComment();
                  }}
                  class="rounded-(--radius) bg-primary px-3 py-2 active:bg-primary/90 disabled:opacity-50"
                >
                  <Text class="text-xs text-primary-foreground">发送</Text>
                </Button>
              </View>
              <If when={artifactCommentMessage()}>
                {(text) => (
                  <Text
                    testID="artifact-comment-message"
                    class="text-xs text-muted-foreground"
                  >
                    {text()}
                  </Text>
                )}
              </If>
            </View>
          </If>

          <View class="flex-row flex-wrap items-center justify-between gap-2">
            <View class="flex-row items-center gap-2">
              <Button
                testID="artifact-save"
                disabled={artifactBusy() || !artifactTitle().trim()}
                onPress={() => {
                  void saveArtifact();
                }}
                class="rounded-(--radius) bg-primary px-3 py-1.5 active:bg-primary/90 disabled:opacity-50"
              >
                <Text class="text-sm text-primary-foreground">
                  {artifactBusy() ? "保存中…" : "保存"}
                </Text>
              </Button>
              <Button
                testID="artifact-copy"
                onPress={() => {
                  void copyArtifact();
                }}
                class="rounded-(--radius) border border-border px-3 py-1.5 active:bg-muted"
              >
                <Text class="text-sm text-foreground">复制</Text>
              </Button>
              <If when={Boolean(activeArtifactId())}>
                <Button
                  testID="artifact-download"
                  disabled={artifactDownloadBusy()}
                  onPress={() => {
                    void downloadArtifact();
                  }}
                  class="rounded-(--radius) border border-border px-3 py-1.5 active:bg-muted disabled:opacity-50"
                >
                  <Text class="text-sm text-foreground">
                    {artifactDownloadBusy() ? "准备中…" : "下载"}
                  </Text>
                </Button>
                <Button
                  testID="artifact-comments"
                  onPress={() => {
                    artifactCommentsOpen.update((value) => !value);
                    if (artifactCommentsOpen()) {
                      const artifact = artifacts().find(
                        (item) => item.id === activeArtifactId(),
                      );
                      if (artifact) void loadArtifactComments(artifact.id);
                    }
                  }}
                  class="rounded-(--radius) border border-border px-3 py-1.5 active:bg-muted"
                >
                  <Text class="text-sm text-foreground">
                    评论{artifactComments().length > 0 ? ` (${artifactComments().length})` : ""}
                  </Text>
                </Button>
                <Button
                  testID="artifact-history"
                  onPress={() => {
                    const artifact = artifacts().find(
                      (item) => item.id === activeArtifactId(),
                    );
                    if (artifact) openArtifactHistory(artifact);
                  }}
                  class="rounded-(--radius) border border-border px-3 py-1.5 active:bg-muted"
                >
                  <Text class="text-sm text-foreground">历史</Text>
                </Button>
                <Button
                  testID="artifact-share"
                  onPress={() => {
                    const artifact = artifacts().find(
                      (item) => item.id === activeArtifactId(),
                    );
                    if (artifact) openArtifactShareDialog(artifact);
                  }}
                  class="rounded-(--radius) border border-border px-3 py-1.5 active:bg-muted"
                >
                  <Text class="text-sm text-foreground">分享</Text>
                </Button>
                <Button
                  testID="artifact-site"
                  onPress={() => {
                    const artifact = artifacts().find(
                      (item) => item.id === activeArtifactId(),
                    );
                    if (artifact) siteTarget.set(artifact);
                  }}
                  class="rounded-(--radius) border border-border px-3 py-1.5 active:bg-muted"
                >
                  <Text class="text-sm text-foreground">网站</Text>
                </Button>
                <Button
                  testID="artifact-delete"
                  onPress={() => {
                    void removeArtifact();
                  }}
                  class="rounded-(--radius) px-3 py-1.5 active:bg-destructive/10"
                >
                  <Text class="text-sm text-destructive">删除</Text>
                </Button>
              </If>
            </View>
            <Text testID="artifact-status" class="text-xs text-muted-foreground">
              {artifactMessage() ??
                (activeArtifactId()
                  ? `版本 ${artifacts().find((item) => item.id === activeArtifactId())?.version ?? 1}`
                  : "新画布")}
            </Text>
          </View>
        </Dialog>
      </If>

      <If when={artifactShareOpen()}>
        <Dialog closeOnBackdropPress={true}
          testID="artifact-share-dialog"
          open={true}
          onOpenChange={({ open }) => {
            if (!open) closeArtifactShareDialog();
          }}
          animation="fade"
          backdropClass="bg-black/30"
          accessibilityLabel="分享画布"
          class="m-auto w-[560px] gap-3 rounded-(--radius) bg-background p-4"
        >
          <View class="flex-row items-center justify-between">
            <Text class="text-base font-semibold text-foreground">
              分享画布 ·{" "}
              {artifacts().find((item) => item.id === artifactShareTargetId())?.title ?? ""}
            </Text>
            <Button
              testID="artifact-share-close"
              onPress={closeArtifactShareDialog}
              class="rounded-(--radius) border border-border px-2 py-1 active:bg-muted"
            >
              <Text class="text-sm text-foreground">关闭</Text>
            </Button>
          </View>
          <Text class="text-xs text-muted-foreground">
            公开页面只包含当前已保存的画布标题、语言与内容，不包含会话、账号或协作者信息。
          </Text>
          <Button
            testID="artifact-share-create"
            disabled={artifactShareBusy() || !artifactShareTargetId()}
            onPress={() => {
              void createArtifactShareLink();
            }}
            class="items-center rounded-(--radius) bg-primary px-3 py-2 active:bg-primary/90 disabled:opacity-50"
          >
            <Text class="text-sm text-primary-foreground">
              {artifactShareBusy() ? "正在生成…" : "生成新链接"}
            </Text>
          </Button>
          <If when={artifactShareUrl()}>
            {(url) => (
              <View class="gap-2 rounded-(--radius) border border-primary/30 bg-primary/5 p-2">
                <TextView
                  testID="artifact-share-link"
                  markdown={url() ?? ""}
                  selectable
                  class="text-xs text-foreground"
                />
                <Button
                  testID="artifact-share-copy"
                  onPress={() => {
                    void copyArtifactShareLink();
                  }}
                  class="self-start rounded-(--radius) border border-border bg-background px-2 py-1 active:bg-muted"
                >
                  <Text class="text-xs text-foreground">复制链接</Text>
                </Button>
              </View>
            )}
          </If>
          <If when={artifactShares().length > 0}>
            <Scroll style={{ maxHeight: 180 }} contentStyle={{ gap: 6 }}>
              <Each of={artifactShares()} key={(share) => share.id}>
                {(share) => (
                  <View
                    testID={`artifact-share-row-${share().id}`}
                    class="flex-row items-center justify-between gap-2 rounded-(--radius) border border-border px-2 py-1.5"
                  >
                    <View class="flex-1">
                      <Text class="text-xs text-foreground" style={{ numberOfLines: 1 }}>
                        {share().revoked_at
                          ? "已撤销"
                          : share().expires_at
                            ? `有效期至 ${share().expires_at}`
                            : "长期有效"}{" "}
                        · {share().id}
                      </Text>
                    </View>
                    <If when={!share().revoked_at}>
                      <Button
                        testID={`artifact-share-revoke-${share().id}`}
                        onPress={() => {
                          void revokeArtifactShareLink(share());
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
          <If when={artifactShareMessage()}>
            {(message) => (
              <Text testID="artifact-share-message" class="text-xs text-muted-foreground">
                {message()}
              </Text>
            )}
          </If>
        </Dialog>
      </If>

      <If when={siteTarget()}>
        {(artifact) => (
          <SitePanel
            artifact={artifact()}
            onClose={() => siteTarget.set(null)}
          />
        )}
      </If>

      <If when={artifactHistoryOpen()}>
        <Dialog closeOnBackdropPress={true}
          testID="artifact-history-dialog"
          open={true}
          onOpenChange={({ open }) => {
            if (!open) closeArtifactHistory();
          }}
          animation="fade"
          backdropClass="bg-black/30"
          accessibilityLabel="画布版本历史"
          class="m-auto w-[620px] gap-3 rounded-(--radius) bg-background p-4"
          style={{ maxWidth: "95%" }}
        >
          <View class="flex-row items-center justify-between">
            <Text class="text-base font-semibold text-foreground">
              版本历史 ·{" "}
              {artifacts().find((item) => item.id === artifactHistoryTargetId())?.title ?? ""}
            </Text>
            <Button
              testID="artifact-history-close"
              onPress={closeArtifactHistory}
              class="rounded-(--radius) border border-border px-2 py-1 active:bg-muted"
            >
              <Text class="text-sm text-foreground">关闭</Text>
            </Button>
          </View>
          <Text class="text-xs text-muted-foreground">
            恢复旧版本会创建一个新版本，不会覆盖已有历史。
          </Text>
          <If when={artifactVersions().length > 0}>
            <Scroll style={{ maxHeight: 360 }} contentStyle={{ gap: 8 }}>
              <Each of={artifactVersions()} key={(version) => String(version.version)}>
                {(version) => (
                  <View
                    testID={`artifact-version-${version().version}`}
                    class="gap-2 rounded-(--radius) border border-border p-3"
                  >
                    <View class="flex-row items-center justify-between gap-2">
                      <View class="flex-1">
                        <Text class="text-sm font-medium text-foreground">
                          v{version().version} · {version().title}
                        </Text>
                        <Text class="text-xs text-muted-foreground">
                          {version().created_at ?? "—"}
                        </Text>
                      </View>
                      <If
                        when={
                          version().version ===
                          (artifacts().find(
                            (item) => item.id === artifactHistoryTargetId(),
                          )?.version ?? -1)
                        }
                        else={
                          <Button
                            testID={`artifact-restore-${version().version}`}
                            disabled={artifactHistoryBusy()}
                            onPress={() => {
                              void restoreArtifact(version().version);
                            }}
                            class="rounded-(--radius) border border-border px-2 py-1 active:bg-muted disabled:opacity-50"
                          >
                            <Text class="text-xs text-foreground">恢复</Text>
                          </Button>
                        }
                      >
                        <Text class="text-xs text-primary">当前版本</Text>
                      </If>
                    </View>
                    <Text
                      class="text-xs text-muted-foreground"
                      style={{ numberOfLines: 3 }}
                    >
                      {version().content}
                    </Text>
                  </View>
                )}
              </Each>
            </Scroll>
          </If>
          <If when={artifactHistoryBusy() && artifactVersions().length === 0}>
            <Text class="text-xs text-muted-foreground">正在加载版本历史…</Text>
          </If>
          <If when={artifactHistoryMessage()}>
            {(message) => (
              <Text testID="artifact-history-message" class="text-xs text-muted-foreground">
                {message()}
              </Text>
            )}
          </If>
        </Dialog>
      </If>

      <If when={promptOpen()}>
        <Dialog closeOnBackdropPress={true}
          testID="prompt-dialog"
          open={true}
          onOpenChange={({ open }) => {
            if (!open) closePromptLibrary();
          }}
          animation="fade"
          backdropClass="bg-black/30"
          accessibilityLabel="提示词库"
          class="m-auto w-[560px] gap-3 rounded-(--radius) bg-background p-4"
          style={{ maxWidth: "95%" }}
        >
          <View class="flex-row items-center justify-between">
            <Text class="text-base font-semibold text-foreground">提示词库</Text>
            <Button
              testID="prompt-close"
              onPress={closePromptLibrary}
              class="rounded-(--radius) border border-border px-2 py-1 active:bg-muted"
            >
              <Text class="text-sm text-foreground">关闭</Text>
            </Button>
          </View>
          <View class="flex-row items-center gap-2">
            <Input
              testID="prompt-title-input"
              value={promptTitle()}
              onChange={({ value }) => promptTitle.set(value)}
              placeholder="提示词标题（可选）"
              style={{
                flex: 1,
                paddingHorizontal: 10,
                paddingVertical: 8,
                borderWidth: 1,
                borderColor: token("input"),
                borderRadius: 8,
              }}
            />
            <Button
              testID="prompt-save"
              disabled={promptBusy() || !draft().trim()}
              onPress={() => {
                void saveDraftAsPrompt();
              }}
              class="rounded-(--radius) bg-primary px-3 py-2 active:bg-primary/90 disabled:opacity-50"
            >
              <Text class="text-sm text-primary-foreground">
                {promptBusy() ? "保存中…" : "保存当前输入"}
              </Text>
            </Button>
          </View>
          <If when={promptMessage()}>
            {(text) => (
              <Text testID="prompt-message" class="text-xs text-muted-foreground">
                {text()}
              </Text>
            )}
          </If>
          <If when={prompts().length === 0}>
            <Text testID="prompt-empty" class="text-sm text-muted-foreground">
              还没有保存的提示词
            </Text>
          </If>
          <Scroll style={{ maxHeight: 320 }} contentStyle={{ gap: 6 }}>
            <Each of={prompts()} key={(prompt) => prompt.id}>
              {(prompt) => (
                <View
                  testID={`prompt-row-${prompt().id}`}
                  class="flex-row items-center gap-2 rounded-(--radius) border border-border p-2"
                >
                  <View class="flex-1 gap-0.5">
                    <Text class="text-sm text-foreground" style={{ numberOfLines: 1 }}>
                      {prompt().title}
                    </Text>
                    <Text
                      class="text-xs text-muted-foreground"
                      style={{ numberOfLines: 2 }}
                    >
                      {prompt().body}
                    </Text>
                  </View>
                  <Button
                    testID={`prompt-use-${prompt().id}`}
                    onPress={() => usePrompt(prompt())}
                    class="rounded-(--radius) border border-border px-2 py-1 active:bg-muted"
                  >
                    <Text class="text-xs text-foreground">使用</Text>
                  </Button>
                  <Button
                    testID={`prompt-delete-${prompt().id}`}
                    onPress={() => {
                      void removePrompt(prompt().id);
                    }}
                    class="rounded-(--radius) px-2 py-1 active:bg-destructive/10"
                  >
                    <Text class="text-xs text-destructive">删除</Text>
                  </Button>
                </View>
              )}
            </Each>
          </Scroll>
        </Dialog>
      </If>

      <If when={voiceOpen()}>
        <Dialog closeOnBackdropPress={true}
          testID="voice-dialog"
          open={true}
          onOpenChange={({ open }) => {
            if (!open) closeVoice();
          }}
          animation="fade"
          backdropClass="bg-black/30"
          accessibilityLabel="语音模式"
          class="m-auto w-[460px] gap-3 rounded-(--radius) bg-background p-4"
          style={{ maxWidth: "95%" }}
        >
          <View class="flex-row items-center justify-between">
            <Text class="text-base font-semibold text-foreground">语音模式</Text>
            <Button
              testID="voice-close"
              onPress={closeVoice}
              class="rounded-(--radius) border border-border px-2 py-1 active:bg-muted"
            >
              <Text class="text-sm text-foreground">关闭</Text>
            </Button>
          </View>
          <View class="items-center gap-3 py-2">
            <Text testID="voice-status" class="text-sm text-muted-foreground">
              {voiceStatus() ??
                (voiceAvailable() ? "点击开始说话" : "当前平台不支持语音识别")}
            </Text>
            <View
              class="w-full rounded-(--radius) border border-border bg-muted/30 p-3"
              style={{ minHeight: 72 }}
            >
              <Text testID="voice-transcript" class="text-base text-foreground">
                {voiceTranscript() || "（尚未识别到内容）"}
              </Text>
            </View>
            <View class="flex-row flex-wrap items-center justify-center gap-2">
              <Button
                testID="voice-start"
                disabled={!voiceAvailable() || voiceListening()}
                onPress={startVoiceListening}
                class="rounded-(--radius) bg-primary px-3 py-1.5 active:bg-primary/90 disabled:opacity-50"
              >
                <Text class="text-sm text-primary-foreground">
                  {voiceListening() ? "聆听中…" : "开始说话"}
                </Text>
              </Button>
              <Button
                testID="voice-stop"
                disabled={!voiceListening()}
                onPress={stopVoiceListening}
                class="rounded-(--radius) border border-border px-3 py-1.5 active:bg-muted disabled:opacity-50"
              >
                <Text class="text-sm text-foreground">停止</Text>
              </Button>
              <Button
                testID="voice-send"
                disabled={!voiceTranscript().trim() || running()}
                onPress={sendVoiceTranscript}
                class="rounded-(--radius) border border-border px-3 py-1.5 active:bg-muted disabled:opacity-50"
              >
                <Text class="text-sm text-foreground">发送</Text>
              </Button>
            </View>
            <View class="flex-row flex-wrap items-center justify-center gap-2">
              <Button
                testID="voice-autospeak"
                onPress={toggleVoiceAutoSpeak}
                class="rounded-(--radius) border border-border px-3 py-1.5 active:bg-muted"
              >
                <Text class="text-xs text-foreground">
                  {voiceAutoSpeak() ? "自动朗读：开" : "自动朗读：关"}
                </Text>
              </Button>
              <Button
                testID="voice-continuous"
                onPress={toggleVoiceContinuous}
                class="rounded-(--radius) border border-border px-3 py-1.5 active:bg-muted"
              >
                <Text class="text-xs text-foreground">
                  {voiceContinuous() ? "连续对话：开" : "连续对话：关"}
                </Text>
              </Button>
              <If when={speaking()}>
                <Button
                  testID="voice-stop-speaking"
                  onPress={() => stopSpeaking(true)}
                  class="rounded-(--radius) border border-border px-3 py-1.5 active:bg-destructive/10"
                >
                  <Text class="text-xs text-destructive">停止朗读</Text>
                </Button>
              </If>
            </View>
            <If when={voiceError()}>
              {(message) => (
                <Text testID="voice-error" class="text-xs text-destructive">
                  {message()}
                </Text>
              )}
            </If>
          </View>
        </Dialog>
      </If>
      <If when={pulseOpen()}>
        <PulsePanel onClose={() => pulseOpen.set(false)} />
      </If>
      <If when={activityOpen()}>
        <ActivityPanel
          onOpenLink={openActivityLink}
          onClose={() => activityOpen.set(false)}
        />
      </If>
      <If when={searchOpen()}>
        <GlobalSearchPanel
          onOpenSession={openSearchSession}
          onOpenProject={openSearchProject}
          onOpenArtifact={openSearchArtifact}
          onOpenFiles={openSearchFiles}
          onOpenKnowledge={openSearchKnowledge}
          onClose={() => searchOpen.set(false)}
        />
      </If>
      <If when={lockedChatsOpen()}>
        <LockedChatsPanel
          onClose={() => lockedChatsOpen.set(false)}
          onOpenSession={openLockedSession}
          onSessionsChanged={(rows) => lockedSessions.set(rows)}
          onSessionUnlocked={() => {
            void loadSessions();
          }}
        />
      </If>
      <If when={mcpAccountsOpen()}>
        <McpAccountPanel
          servers={mcpServers}
          selected={selectedMcpAccounts}
          onSelect={selectMcpAccount}
          onClose={() => mcpAccountsOpen.set(false)}
        />
      </If>
      <If when={spaceOpen()}>
        <SpacePanel
          initialTab={spaceInitialTab()}
          canCreatePage={() => activeSessionId() !== null}
          onCreatePage={newPageFromSpace}
          onOpenArtifact={openArtifactFromSpace}
          onClose={() => spaceOpen.set(false)}
        />
      </If>
      <If when={notificationsOpen()}>
        <NotificationsPanel
          notifications={notifications}
          systemPermission={systemNotificationPermission}
          onRefresh={() => {
            void loadNotifications();
          }}
          onMarkRead={(id) => {
            void markOneNotification(id);
          }}
          onMarkAllRead={() => {
            void markAllNotifications();
          }}
          onEnableSystem={() => {
            void enableSystemNotifications();
          }}
          onOpenLink={openNotificationLink}
          onClose={() => notificationsOpen.set(false)}
        />
      </If>
      </View>
      </If>
    </View>
  );
}
