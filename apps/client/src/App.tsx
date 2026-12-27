import {
  cleanup,
  Clipboard,
  keyboardFrame,
  Scroll,
  signal,
  Storage,
  Text,
  View,
  windowSize,
} from "nsh";
import { AlertDialog, Button, Dialog, TextView } from "nsh/base";

import {
  cancelRun,
  createProject,
  createRun,
  createSession,
  decideApproval,
  deleteProject,
  deleteSession,
  exportSession,
  getAuthConfig,
  getMe,
  getRunTree,
  getUsage,
  listRunApprovals,
  listMessages,
  listModels,
  listProjects,
  listSessions,
  readActiveSpace,
  readToken,
  SESSION_PAGE_SIZE,
  searchSessions,
  updateProject,
  updateSession,
  writeActiveSpace,
} from "./api";
import type {
  Approval,
  Membership,
  ModelInfo,
  Project,
  RunTreeNode,
  Session,
  UsageSummary,
} from "./api";
import {
  clearOidcSession,
  completeWebOidcCallback,
  subscribeAuthToken,
  watchOidcCallbacks,
} from "./auth";
import { MODEL_STORAGE_KEY } from "./config";
import { describeError, formatDetail, sortSessions } from "./format";
import type { ChatMessage } from "./format";
import { storedMessagesToChat } from "./messages";
import { DeltaBuffer, subscribeRun } from "./sse";
import type { RunEvent, RunSubscription } from "./sse";
import { ChatPanel } from "./components/ChatPanel";
import { MobileTabs } from "./components/MobileTabs";
import type { MobileSection } from "./components/MobileTabs";
import { SessionSidebar } from "./components/SessionSidebar";
import { SettingsPanel } from "./components/SettingsPanel";
import { TopBar } from "./components/TopBar";

const NARROW_BREAKPOINT = 720;

export function App() {
  const sessions = signal<Session[]>([]);
  const activeSessionId = signal<string | null>(null);
  const projects = signal<Project[]>([]);
  const activeProjectId = signal<string | null>(null);
  const showArchived = signal(false);
  const searchQuery = signal("");
  const models = signal<ModelInfo[]>([]);
  const spaces = signal<Membership[]>([]);
  const activeSpace = signal<string | null>(null);
  const experimental = signal(true);
  const selectedModel = signal<string | null>(null);
  const usage = signal<UsageSummary | null>(null);
  const section = signal<MobileSection>("chat");
  const settingsOpen = signal(false);
  const hasMoreSessions = signal(false);
  const loadingMoreSessions = signal(false);
  const exportOpen = signal(false);
  const exportFormat = signal<"markdown" | "json">("markdown");
  const exportText = signal("");
  const exportMessage = signal<string | null>(null);
  const exportBusy = signal(false);

  const messages = signal<ChatMessage[]>([]);
  const draft = signal("");
  const errorText = signal<string | null>(null);
  const statusText = signal<string | null>(null);
  const running = signal(false);
  const currentRunId = signal<string | null>(null);
  const approvals = signal<Approval[]>([]);
  const runTree = signal<RunTreeNode[]>([]);

  let subscription: RunSubscription | null = null;
  let deltaBuffer: DeltaBuffer | null = null;
  let activeAssistantId: string | null = null;
  let nextLocalId = 0;
  let listSeq = 0;
  let sessionOffset = 0;
  let messagesSeq = 0;
  let loadedSessionId: string | null = null;

  const narrow = (): boolean => windowSize().width < NARROW_BREAKPOINT;
  const isAdmin = (): boolean => {
    const role = spaces().find((space) => space.space_id === activeSpace())?.role;
    return role === "owner" || role === "admin";
  };

  const currentSessionTitle = (): string | null => {
    const id = activeSessionId();
    if (!id) return null;
    const found = sessions().find((session) => session.id === id);
    return found ? found.title || found.id : null;
  };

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
    loadedSessionId = null;
    messages.set([]);
    runTree.set([]);
  };

  const loadSessionMessages = async (
    sessionId: string | null,
    force = false,
  ): Promise<void> => {
    if (!sessionId) {
      clearMessages();
      return;
    }
    if (!force && loadedSessionId === sessionId) return;
    const seq = ++messagesSeq;
    try {
      const rows = await listMessages(sessionId, 200);
      if (seq !== messagesSeq || activeSessionId() !== sessionId) return;
      if (running() && !force) return;
      messages.set(storedMessagesToChat(rows));
      loadedSessionId = sessionId;
      const lastRun = [...rows]
        .reverse()
        .find((message) => message.role === "assistant" && message.run_id)?.run_id;
      if (lastRun) void refreshRunTree(lastRun);
    } catch (error) {
      if (seq === messagesSeq) loadedSessionId = null;
      console.warn("load messages failed:", describeError(error));
    }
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
        activeAssistantId = null;
        running.set(false);
        currentRunId.set(null);
        approvals.set([]);
        void refreshUsage();
        if (event.runId) void refreshRunTree(event.runId);
        void loadSessionMessages(activeSessionId(), true);
        break;
      case "run.error":
        deltaBuffer?.flush();
        deltaBuffer = null;
        finishStreaming();
        activeAssistantId = null;
        running.set(false);
        currentRunId.set(null);
        approvals.set([]);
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
        {
          const runId = event.runId ?? currentRunId();
          if (runId) void refreshApprovals(runId);
        }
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

  const send = async (): Promise<void> => {
    const text = draft().trim();
    if (!text || running()) return;
    errorText.set(null);
    statusText.set(null);
    approvals.set([]);
    draft.set("");
    running.set(true);
    try {
      const token = await readToken();
      if (!token) throw new Error("未登录：未找到访问令牌");
      let sessionId = activeSessionId();
      if (!sessionId) {
        const created = await createSession(text.slice(0, 40), {
          projectId: activeProjectId(),
        });
        sessions.update((list) => sortSessions([created, ...list]));
        sessionId = created.id;
        activeSessionId.set(created.id);
        loadedSessionId = created.id;
      } else if (loadedSessionId !== sessionId) {
        await loadSessionMessages(sessionId, true);
      }
      appendMessage({ id: localId("user"), role: "user", text, streaming: false });
      const run = await createRun(sessionId, text, { model: selectedModel() });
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
    if (active && sorted.some((session) => session.id === active)) return;
    if (opts.keepActive && active) return;
    const next = sorted.length > 0 ? sorted[0].id : null;
    activeSessionId.set(next);
    void loadSessionMessages(next);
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
      if (selected && !catalogue.some((model) => `${model.provider}:${model.id}` === selected)) {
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

  const loadWorkspaceData = async (): Promise<void> => {
    await Promise.all([loadSessions(), loadProjects(), loadModels(), refreshUsage()]);
  };

  const refreshWorkspace = async (): Promise<void> => {
    try {
      const authConfig = await getAuthConfig();
      experimental.set(authConfig.features?.experimental ?? true);
      const current = await getMe();
      spaces.set(current.memberships);
      const preferences = current.preferences ?? {};
      showArchived.set(Boolean(preferences.show_archived));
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
      } else {
        sessions.set([]);
        projects.set([]);
        models.set([]);
        usage.set(null);
        clearMessages();
        statusText.set("请先在“设置 → 团队”接受空间邀请");
      }
    } catch (error) {
      // Older gateways and offline fixtures may not expose /me yet. Fall
      // back to the legacy implicit active space so chat remains usable.
      console.warn("workspace discovery failed:", describeError(error));
      experimental.set(true);
      spaces.set([]);
      activeSpace.set(await readActiveSpace());
      await loadWorkspaceData();
    }
  };

  const selectSpace = (spaceId: string): void => {
    if (spaceId === activeSpace()) return;
    stop();
    activeSpace.set(spaceId);
    void writeActiveSpace(spaceId).then(() => {
      activeSessionId.set(null);
      activeProjectId.set(null);
      clearMessages();
      errorText.set(null);
      statusText.set(null);
      void loadWorkspaceData();
    });
  };

  const logout = async (): Promise<void> => {
    stop();
    await clearOidcSession();
    await writeActiveSpace(null);
    spaces.set([]);
    activeSpace.set(null);
    sessions.set([]);
    projects.set([]);
    models.set([]);
    usage.set(null);
    clearMessages();
    activeSessionId.set(null);
    activeProjectId.set(null);
    settingsOpen.set(false);
    exportOpen.set(false);
    hasMoreSessions.set(false);
    loadingMoreSessions.set(false);
    sessionOffset = 0;
    statusText.set("已退出登录");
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

  const applySessionUpdate = (updated: Session): void => {
    const searching = searchQuery().trim().length > 0;
    const shouldStay = searching || (showArchived() ? Boolean(updated.archived) : !updated.archived);
    if (!shouldStay) {
      const remaining = sortSessions(
        sessions().filter((session) => session.id !== updated.id),
      );
      sessions.set(remaining);
      if (activeSessionId() === updated.id) {
        const next = remaining.length > 0 ? remaining[0].id : null;
        activeSessionId.set(next);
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

  const confirmDeleteSession = async (session: Session): Promise<void> => {
    const result = await AlertDialog.show({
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
      const remaining = sortSessions(
        sessions().filter((item) => item.id !== session.id),
      );
      sessions.set(remaining);
      if (activeSessionId() === session.id) {
        const next = remaining.length > 0 ? remaining[0].id : null;
        activeSessionId.set(next);
        clearMessages();
        void loadSessionMessages(next);
      }
    } catch (error) {
      errorText.set(describeError(error));
    }
  };

  const newSession = async (): Promise<void> => {
    if (running()) stop();
    errorText.set(null);
    try {
      const created = await createSession(undefined, { projectId: activeProjectId() });
      sessions.update((list) => sortSessions([created, ...list]));
      activeSessionId.set(created.id);
      clearMessages();
      loadedSessionId = created.id;
      if (narrow()) section.set("chat");
    } catch (error) {
      errorText.set(describeError(error));
    }
  };

  const selectSession = (id: string): void => {
    if (id === activeSessionId()) {
      if (narrow()) section.set("chat");
      return;
    }
    if (running()) stop();
    activeSessionId.set(id);
    clearMessages();
    errorText.set(null);
    statusText.set(null);
    void loadSessionMessages(id);
    if (narrow()) section.set("chat");
  };

  const handleSearchChange = (value: string): void => {
    searchQuery.set(value);
    errorText.set(null);
    void loadSessions();
  };

  const toggleArchived = (): void => {
    showArchived.update((value) => !value);
    searchQuery.set("");
    errorText.set(null);
    void loadSessions();
  };

  const selectProject = (projectId: string | null): void => {
    activeProjectId.set(projectId);
    searchQuery.set("");
    errorText.set(null);
    void loadSessions();
  };

  const createProjectAction = async (name: string, instructions: string): Promise<boolean> => {
    errorText.set(null);
    try {
      const created = await createProject({
        name,
        instructions: instructions.length > 0 ? instructions : undefined,
      });
      projects.update((list) => [...list, created]);
      activeProjectId.set(created.id);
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
  ): Promise<boolean> => {
    errorText.set(null);
    try {
      const updated = await updateProject(id, { name, instructions });
      projects.update((list) =>
        list.map((project) => (project.id === id ? { ...project, ...updated } : project)),
      );
      return true;
    } catch (error) {
      errorText.set(describeError(error));
      return false;
    }
  };

  const deleteProjectAction = async (project: Project): Promise<boolean> => {
    const result = await AlertDialog.show({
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
      await deleteProject(project.id);
      projects.update((list) => list.filter((item) => item.id !== project.id));
      if (activeProjectId() === project.id) {
        activeProjectId.set(null);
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
    updateMessage(id, (message) => ({ ...message, collapsed: !message.collapsed }));
  };

  const showSidebar = (): boolean => !narrow() || section() === "sessions";
  const showMain = (): boolean => !narrow() || section() === "chat";
  const showMobileSettings = (): boolean => narrow() && section() === "settings";

  void refreshWorkspace();
  void loadStoredModel();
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
  });

  return (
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

      <View class="flex-1 flex-row">
        <If when={showSidebar()}>
          <SessionSidebar
            sessions={sessions}
            activeSessionId={activeSessionId}
            projects={projects}
            activeProjectId={activeProjectId}
            showArchived={showArchived}
            searchQuery={searchQuery}
            narrow={narrow}
            onSelectSession={selectSession}
            onNewSession={() => {
              void newSession();
            }}
            onRenameSession={renameSession}
            onTogglePin={togglePin}
            onToggleArchive={toggleArchive}
            onDeleteSession={confirmDeleteSession}
            onSearchChange={handleSearchChange}
            onToggleArchived={toggleArchived}
            onSelectProject={selectProject}
            onCreateProject={createProjectAction}
            onUpdateProject={updateProjectAction}
            onDeleteProject={deleteProjectAction}
            hasMoreSessions={hasMoreSessions}
            loadingMoreSessions={loadingMoreSessions}
            onLoadMoreSessions={() => {
              void loadMoreSessions();
            }}
          />
        </If>

        <If when={showMain()}>
          <View class="flex-1">
            <TopBar
              models={models}
              spaces={spaces}
              activeSpace={activeSpace}
              selectedModel={selectedModel}
              usage={usage}
              narrow={narrow}
              onSelectModel={selectModel}
              onSelectSpace={selectSpace}
              onOpenSettings={() => settingsOpen.set(true)}
            />
            <ChatPanel
              title={currentSessionTitle}
              messages={messages}
              draft={draft}
              running={running}
              approvals={approvals}
              runTree={runTree}
              narrow={narrow}
              onDraftChange={(value) => draft.set(value)}
              onSend={() => {
                void send();
              }}
              onStop={stop}
              onToggleTool={toggleTool}
              onDecideApproval={(id, decision) => {
                void decideRunApproval(id, decision);
              }}
              onExport={openExport}
            />
          </View>
        </If>

        <If when={showMobileSettings()}>
          <View class="flex-1">
            <SettingsPanel
              experimental={experimental()}
              canReadAudit={isAdmin()}
              canManageCredentials={isAdmin()}
              onProfileUpdated={() => void refreshWorkspace()}
              onLogout={() => void logout()}
            />
          </View>
        </If>
      </View>

      <If when={narrow() && keyboardFrame().height === 0}>
        <MobileTabs section={section} onChange={(next) => section.set(next)} />
      </If>

      <If when={settingsOpen()}>
        <Dialog
          testID="settings-dialog"
          open={true}
          onOpenChange={({ open }) => {
            if (!open) settingsOpen.set(false);
          }}
          animation="fade"
          backdropClass="bg-black/30"
          accessibilityLabel="设置"
          class="m-auto w-[560px] gap-2 rounded-(--radius) bg-background p-4"
        >
          <View style={{ height: 420 }}>
            <SettingsPanel
              experimental={experimental()}
              canReadAudit={isAdmin()}
              canManageCredentials={isAdmin()}
              onProfileUpdated={() => void refreshWorkspace()}
              onLogout={() => {
                void logout();
              }}
              onClose={() => settingsOpen.set(false)}
            />
          </View>
        </Dialog>
      </If>

      <If when={exportOpen()}>
        <Dialog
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
    </View>
  );
}
