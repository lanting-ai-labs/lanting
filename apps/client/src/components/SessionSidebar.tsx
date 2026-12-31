import { List, openUrl, signal, Text, token, View } from "nsh";
import type { Accessor } from "nsh";
import { Button, Checkbox, Dialog, Input, Select } from "nsh/base";
import type { SelectItem } from "nsh/base";
import { Application } from "nsh/desktop";
import { LocalWorkspace } from "client-native";
import { checkForUpdate, downloadUpdate, installAndRestart, shellInfo } from "nsh/updater";
import type { AppUpdate } from "nsh/updater";

import type { Project, Session } from "../api";
import { isNativeDesktop } from "../config";
import type { StoredAccount } from "../vault";
import { UiIcon } from "./UiIcon";

const ALL_PROJECTS = "__all__";
const NO_PROJECT = "__none__";
const ADD_ACCOUNT = "__add__";
const ACTION_ABOUT = "__about__";
const ACTION_LOGOUT = "__logout__";
const ACTION_QUIT = "__quit__";
const projectVisibilityItems: SelectItem[] = [
  { value: "space", title: "空间成员可见" },
  { value: "private", title: "仅协作者可见" },
];
type ProjectSource = "none" | "local" | "git";
const projectSourceItems: SelectItem[] = [
  { value: "none", title: "不关联" },
  { value: "local", title: "本机文件夹" },
  { value: "git", title: "Git 仓库" },
];

function folderName(path: string): string {
  return path.trim().split(/[\\/]/).filter(Boolean).pop() ?? "";
}

function repositoryName(url: string): string {
  const trimmed = url.trim().replace(/[\\/]+$/, "").replace(/\.git$/i, "");
  if (!trimmed) return "";
  const scp = /^git@[^:]+:(.+)$/.exec(trimmed);
  const path = scp?.[1] ?? trimmed;
  return folderName(path);
}

function validRepositoryUrl(url: string): boolean {
  const value = url.trim();
  if (!value || value.length > 2048 || value.includes("\0")) return false;
  if (/^git@[A-Za-z0-9.-]+:[^/].+/.test(value)) return true;
  try {
    const parsed = new URL(value);
    return (
      (parsed.protocol === "http:" ||
        parsed.protocol === "https:" ||
        parsed.protocol === "ssh:") &&
      !parsed.username &&
      !parsed.password &&
      Boolean(parsed.hostname)
    );
  } catch {
    return false;
  }
}

const fieldStyle = () => ({
  paddingHorizontal: 10,
  paddingVertical: 10,
  borderWidth: 1,
  borderColor: token("input"),
  borderRadius: 8,
});

export interface SessionSidebarProps {
  sessions: Accessor<Session[]>;
  activeSessionId: Accessor<string | null>;
  projects: Accessor<Project[]>;
  activeProjectId: Accessor<string | null>;
  activeLocalProjectPath?: Accessor<string | null>;
  showArchived: Accessor<boolean>;
  accounts: Accessor<StoredAccount[]>;
  activeAccountId: Accessor<string | null>;
  narrow: Accessor<boolean>;
  onSelectSession: (id: string) => void;
  onNewSession: () => void;
  onOpenSpace?: () => void;
  onOpenTasks?: () => void;
  onOpenLockedChats: () => void;
  onImportShare: (input: string) => Promise<boolean>;
  onRenameSession: (id: string, title: string) => Promise<void>;
  onTogglePin: (session: Session) => Promise<void>;
  onToggleArchive: (session: Session) => Promise<void>;
  onLockSession: (session: Session) => Promise<void>;
  onDeleteSession: (session: Session) => Promise<void>;
  onMoveSessions: (ids: string[], projectId: string | null) => Promise<boolean>;
  onOpenSearch?: () => void;
  onOpenSettings: () => void;
  onLogout?: () => void;
  onSwitchAccount: (userId: string) => void;
  onAddAccount: () => void;
  onToggleArchived: () => void;
  onSelectProject: (projectId: string | null) => void;
  onCreateProject: (
    name: string,
    instructions: string,
    visibility: "space" | "private",
    repositoryUrl: string | null,
    localPath: string | null,
  ) => Promise<boolean>;
  onUpdateProject: (
    id: string,
    name: string,
    instructions: string,
    visibility: "space" | "private",
    repositoryUrl: string | null,
    localPath: string | null,
  ) => Promise<boolean>;
  onShareProject: (project: Project) => void;
  onManageProjectMembers: (project: Project) => void;
  onDeleteProject: (project: Project) => Promise<boolean>;
  hasMoreSessions: Accessor<boolean>;
  loadingMoreSessions: Accessor<boolean>;
  onLoadMoreSessions: () => void;
  onCloseSidebar?: () => void;
}

export function SessionSidebar(props: SessionSidebarProps) {
  const renamingId = signal<string | null>(null);
  const renameDraft = signal("");
  const batchMode = signal(false);
  const batchScope = signal("");
  const selectedBatchIds = signal<string[]>([]);
  const moveDialogOpen = signal(false);
  const moveSessionIds = signal<string[]>([]);
  const moveTargetProjectId = signal<string | null>(null);
  const moveBusy = signal(false);

  const projectDialogOpen = signal(false);
  const editingProjectId = signal<string | null>(null);
  const projectName = signal("");
  const projectInstructions = signal("");
  const projectVisibility = signal<"space" | "private">("space");
  const projectSource = signal<ProjectSource>("none");
  const projectRepositoryUrl = signal("");
  const projectLocalPath = signal("");
  const projectSourceMessage = signal<string | null>(null);
  const importDialogOpen = signal(false);
  const importInput = signal("");
  const importBusy = signal(false);
  const sessionMenuId = signal<string | null>(null);
  const aboutOpen = signal(false);
  const updateMessage = signal<string | null>(null);
  const updateBusy = signal(false);
  const availableUpdate = signal<AppUpdate | null>(null);
  const updateProgress = signal<number | null>(null);

  const accountItems = (): SelectItem[] => [
    ...props.accounts().map((account) => ({
      value: `account:${account.user_id}`,
      title: account.display_name || account.email,
      group: "切换账号",
    })),
    { value: ADD_ACCOUNT, title: "添加账号", group: "账号" },
    { value: ACTION_ABOUT, title: "关于 Lanting", group: "更多" },
    { value: ACTION_LOGOUT, title: "退出登录", group: "更多" },
    { value: ACTION_QUIT, title: "退出应用", group: "更多" },
  ];
  const activeAccountTitle = (): string => {
    const id = props.activeAccountId();
    const account = props.accounts().find((item) => item.user_id === id);
    if (!account) return "添加账号";
    return account.display_name || account.email;
  };
  const accountInitial = (): string => {
    const title = activeAccountTitle().trim();
    return title ? title.charAt(0).toUpperCase() : "L";
  };
  const activeAccountEmail = (): string =>
    props.accounts().find((item) => item.user_id === props.activeAccountId())
      ?.email ?? "当前账号";

  const checkUpdate = async (): Promise<void> => {
    updateBusy.set(true);
    updateMessage.set(null);
    updateProgress.set(null);
    try {
      const update = await checkForUpdate({ locale: "zh-CN" });
      availableUpdate.set(update);
      updateMessage.set(update ? `发现新版本 ${update.version}` : "当前已是最新版本");
    } catch (error) {
      updateMessage.set(
        error instanceof Error ? error.message : "检查更新失败",
      );
    } finally {
      updateBusy.set(false);
    }
  };

  const installUpdate = async (): Promise<void> => {
    const update = availableUpdate();
    if (!update) return;
    updateBusy.set(true);
    updateMessage.set(null);
    try {
      if (!update.canInstall) {
        await openUrl(update.url);
        updateMessage.set("已打开下载页面");
        return;
      }
      updateProgress.set(0);
      await downloadUpdate((progress) => {
        if (progress.total) {
          updateProgress.set(
            Math.min(100, Math.round((progress.received / progress.total) * 100)),
          );
        }
      });
      await installAndRestart();
    } catch (error) {
      updateMessage.set(
        error instanceof Error ? error.message : "更新失败",
      );
    } finally {
      updateBusy.set(false);
    }
  };

  const projectItems = (): SelectItem[] => [
    { value: ALL_PROJECTS, title: "全部项目" },
    ...props.projects().map((project) => ({ value: project.id, title: project.name })),
  ];

  const moveProjectItems = (): SelectItem[] => [
    { value: NO_PROJECT, title: "无项目" },
    ...props.projects().map((project) => ({ value: project.id, title: project.name })),
  ];

  const activeProjectName = (): string => {
    const id = props.activeProjectId();
    if (!id) return "全部项目";
    const found = props.projects().find((project) => project.id === id);
    return found ? found.name : id;
  };

  const moveTargetProjectName = (): string => {
    const id = moveTargetProjectId();
    if (!id) return "无项目";
    const found = props.projects().find((project) => project.id === id);
    return found ? found.name : id;
  };

  const moveDialogTitle = (): string => {
    const ids = moveSessionIds();
    if (ids.length === 1) {
      const session = props.sessions().find((item) => item.id === ids[0]);
      return `移动“${session?.title || session?.id || "会话"}”`;
    }
    return `移动 ${ids.length} 个会话`;
  };

  const currentSessionListScope = (): string =>
    `${props.activeProjectId() ?? ""}\u0000${props.showArchived() ? "1" : "0"}`;

  const batchActive = (): boolean =>
    batchMode() && batchScope() === currentSessionListScope();

  const selectedMovableIds = (): string[] => {
    if (!batchActive()) return [];
    const visible = new Set(
      props.sessions().filter((session) => !session.group_chat).map((session) => session.id),
    );
    return selectedBatchIds().filter((id) => visible.has(id));
  };

  const clearBatchSelection = (): void => {
    selectedBatchIds.set([]);
  };

  const closeBatchMode = (): void => {
    batchMode.set(false);
    batchScope.set("");
    clearBatchSelection();
  };

  const toggleBatchMode = (): void => {
    if (batchActive()) {
      closeBatchMode();
      return;
    }
    cancelRename();
    clearBatchSelection();
    batchScope.set(currentSessionListScope());
    batchMode.set(true);
  };

  const toggleBatchSelection = (session: Session): void => {
    if (!batchActive()) return;
    selectedBatchIds.update((ids) =>
      ids.includes(session.id)
        ? ids.filter((id) => id !== session.id)
        : [...ids, session.id],
    );
  };

  const openSingleMove = (session: Session): void => {
    moveSessionIds.set([session.id]);
    moveTargetProjectId.set(session.project_id ?? null);
    moveDialogOpen.set(true);
  };

  const openBatchMove = (): void => {
    const selectedIds = new Set(selectedMovableIds());
    const selected = props.sessions().filter((session) => selectedIds.has(session.id));
    if (selected.length === 0) return;
    const projectIds = selected.map((session) => session.project_id ?? null);
    const commonProject =
      projectIds.every((id) => id === projectIds[0]) ? projectIds[0] : null;
    moveSessionIds.set(selected.map((session) => session.id));
    moveTargetProjectId.set(commonProject);
    moveDialogOpen.set(true);
  };

  const closeMoveDialog = (): void => {
    if (moveBusy()) return;
    moveDialogOpen.set(false);
    moveSessionIds.set([]);
    moveTargetProjectId.set(null);
  };

  const submitMove = async (): Promise<void> => {
    const ids = moveSessionIds();
    if (ids.length === 0) return;
    moveBusy.set(true);
    const ok = await props.onMoveSessions(ids, moveTargetProjectId());
    moveBusy.set(false);
    if (!ok) return;
    moveDialogOpen.set(false);
    moveSessionIds.set([]);
    moveTargetProjectId.set(null);
    closeBatchMode();
  };

  const startRename = (session: Session): void => {
    renamingId.set(session.id);
    renameDraft.set(session.title ?? "");
  };

  const cancelRename = (): void => {
    renamingId.set(null);
    renameDraft.set("");
  };

  const commitRename = async (): Promise<void> => {
    const id = renamingId();
    if (!id) return;
    const title = renameDraft().trim();
    renamingId.set(null);
    renameDraft.set("");
    if (!title) return;
    await props.onRenameSession(id, title);
  };

  const submitProject = async (): Promise<void> => {
    const source = projectSource();
    const repositoryUrl =
      source === "git" ? projectRepositoryUrl().trim() : null;
    const localPath = source === "local" ? projectLocalPath().trim() : null;
    if (source === "git" && !validRepositoryUrl(repositoryUrl ?? "")) {
      projectSourceMessage.set("请输入有效的 GitHub、GitLab 或 SSH 仓库地址");
      return;
    }
    if (source === "local" && !localPath) {
      projectSourceMessage.set("请选择本机项目文件夹");
      return;
    }
    const name =
      projectName().trim() ||
      (source === "local"
        ? folderName(localPath ?? "")
        : source === "git"
          ? repositoryName(repositoryUrl ?? "")
          : "");
    if (!name) {
      projectSourceMessage.set("请输入项目名称");
      return;
    }
    projectSourceMessage.set(null);
    const id = editingProjectId();
    const ok = id
      ? await props.onUpdateProject(
          id,
          name,
          projectInstructions().trim(),
          projectVisibility(),
          repositoryUrl,
          localPath,
        )
      : await props.onCreateProject(
          name,
          projectInstructions().trim(),
          projectVisibility(),
          repositoryUrl,
          localPath,
        );
    if (!ok) return;
    projectName.set("");
    projectInstructions.set("");
    projectVisibility.set("space");
    projectSource.set("none");
    projectRepositoryUrl.set("");
    projectLocalPath.set("");
    projectSourceMessage.set(null);
    editingProjectId.set(null);
    projectDialogOpen.set(false);
  };

  const openCreateProject = (): void => {
    editingProjectId.set(null);
    projectName.set("");
    projectInstructions.set("");
    projectVisibility.set("space");
    projectSource.set("none");
    projectRepositoryUrl.set("");
    projectLocalPath.set("");
    projectSourceMessage.set(null);
    projectDialogOpen.set(true);
  };

  const openEditProject = (): void => {
    const project = props.projects().find((item) => item.id === props.activeProjectId());
    if (!project) return;
    editingProjectId.set(project.id);
    projectName.set(project.name);
    projectInstructions.set(project.instructions ?? "");
    projectVisibility.set(project.visibility ?? "space");
    const localPath = props.activeLocalProjectPath?.() ?? "";
    projectLocalPath.set(localPath);
    projectRepositoryUrl.set(project.repository_url ?? "");
    projectSource.set(
      localPath ? "local" : project.repository_url ? "git" : "none",
    );
    projectSourceMessage.set(null);
    projectDialogOpen.set(true);
  };

  const pickLocalProjectFolder = (): void => {
    projectSourceMessage.set(null);
    try {
      const picked = LocalWorkspace.pickFolder();
      if (!picked) return;
      projectLocalPath.set(picked);
      if (!projectName().trim()) {
        projectName.set(folderName(picked));
      }
    } catch (error) {
      projectSourceMessage.set(
        error instanceof Error
          ? error.message
          : "无法打开文件夹选择器，请手工填写路径",
      );
    }
  };

  const projectCanSubmit = (): boolean => {
    if (projectName().trim()) return true;
    if (projectSource() === "local") return Boolean(projectLocalPath().trim());
    if (projectSource() === "git") {
      return validRepositoryUrl(projectRepositoryUrl());
    }
    return false;
  };

  const closeProjectDialog = (): void => {
    projectDialogOpen.set(false);
    editingProjectId.set(null);
  };

  const shareProject = (): void => {
    const project = props.projects().find((item) => item.id === editingProjectId());
    if (!project) return;
    closeProjectDialog();
    props.onShareProject(project);
  };

  const manageProjectMembers = (): void => {
    const project = props.projects().find((item) => item.id === editingProjectId());
    if (!project) return;
    closeProjectDialog();
    props.onManageProjectMembers(project);
  };

  const removeProject = async (): Promise<void> => {
    const project = props.projects().find((item) => item.id === editingProjectId());
    if (!project) return;
    const ok = await props.onDeleteProject(project);
    if (ok) closeProjectDialog();
  };

  const openImportDialog = (): void => {
    importInput.set("");
    importDialogOpen.set(true);
  };

  const closeImportDialog = (): void => {
    if (importBusy()) return;
    importDialogOpen.set(false);
    importInput.set("");
  };

  const submitImport = async (): Promise<void> => {
    const value = importInput().trim();
    if (!value) return;
    importBusy.set(true);
    try {
      const imported = await props.onImportShare(value);
      if (imported) {
        importDialogOpen.set(false);
        importInput.set("");
      }
    } finally {
      importBusy.set(false);
    }
  };

  return (
    <View
      class={
        props.narrow()
          ? "flex-1 bg-sidebar"
          : "w-[264px] border-r border-sidebar-border bg-sidebar"
      }
    >
      <View class="h-16 flex-row items-center justify-between px-4">
        <View class="flex-row items-center gap-2.5">
          <View class="h-8 w-8 items-center justify-center rounded-[8px] bg-primary">
            <Text class="text-sm font-semibold text-primary-foreground">L</Text>
          </View>
          <Text class="text-[18px] font-semibold text-sidebar-foreground">Lanting</Text>
        </View>
        <If when={props.narrow()}>
          <Button
            testID="mobile-sidebar-close"
            accessibilityLabel="关闭边栏"
            onPress={() => props.onCloseSidebar?.()}
            class="h-9 w-9 items-center justify-center rounded-[8px] active:bg-sidebar-accent"
          >
            <UiIcon name="x" size={19} color={token("sidebar-foreground")} />
          </Button>
        </If>
      </View>

      <View class="gap-0.5 px-2">
        <Button
          testID="new-session"
          accessibilityLabel="新会话"
          onPress={props.onNewSession}
          class="h-10 flex-row items-center gap-3 rounded-[8px] px-3 active:bg-sidebar-accent"
        >
          <UiIcon name="square-pen" size={18} color={token("sidebar-foreground")} />
          <Text class="text-sm font-medium text-sidebar-foreground">新会话</Text>
        </Button>

        <If when={Boolean(props.onOpenSpace)}>
          <Button
            testID="open-space"
            accessibilityLabel="内容中心"
            onPress={props.onOpenSpace}
            class="h-10 flex-row items-center gap-3 rounded-[8px] px-3 active:bg-sidebar-accent"
          >
            <UiIcon name="library" size={18} color={token("sidebar-foreground")} />
            <Text class="text-sm text-sidebar-foreground">内容中心</Text>
          </Button>
        </If>
        <If when={Boolean(props.onOpenTasks)}>
          <Button
            testID="open-tasks"
            accessibilityLabel="定时任务"
            onPress={() => props.onOpenTasks?.()}
            class="h-10 flex-row items-center gap-3 rounded-[8px] px-3 active:bg-sidebar-accent"
          >
            <UiIcon name="clock" size={18} color={token("sidebar-foreground")} />
            <Text class="text-sm text-sidebar-foreground">定时任务</Text>
          </Button>
        </If>
        <Button
          testID="import-share"
          accessibilityLabel="导入分享"
          onPress={openImportDialog}
          class="h-10 flex-row items-center gap-3 rounded-[8px] px-3 active:bg-sidebar-accent"
        >
          <UiIcon name="import" size={18} color={token("sidebar-foreground")} />
          <Text class="text-sm text-sidebar-foreground">导入分享</Text>
        </Button>
      </View>

      <View class="mt-4 gap-1 px-2">
        <View class="h-8 flex-row items-center justify-between px-3">
          <Text class="text-[11px] font-semibold text-muted-foreground">项目</Text>
          <View class="flex-row items-center gap-0.5">
            <If when={props.activeProjectId()}>
              <Button
                testID="edit-project"
                accessibilityLabel="编辑项目"
                onPress={openEditProject}
                class="h-8 w-8 items-center justify-center rounded-[8px] active:bg-sidebar-accent"
              >
                <UiIcon name="pencil" size={15} color={token("muted-foreground")} />
              </Button>
            </If>
            <Button
              testID="new-project"
              accessibilityLabel="新建项目"
              onPress={openCreateProject}
              class="h-8 w-8 items-center justify-center rounded-[8px] active:bg-sidebar-accent"
            >
              <UiIcon name="folder-plus" size={16} color={token("muted-foreground")} />
            </Button>
          </View>
        </View>
        <Select
          testID="project-select"
          items={projectItems()}
          value={props.activeProjectId() ?? ALL_PROJECTS}
          onChange={({ value }) => {
            closeBatchMode();
            props.onSelectProject(
              value === ALL_PROJECTS || value === null ? null : value,
            );
          }}
          accessibilityLabel="项目"
          popupClass="rounded-xl border border-border bg-popover p-1.5 shadow-lg"
          backdropClass="bg-black/30"
          itemClass="rounded-lg px-2.5 py-2 text-sm text-popover-foreground focus:bg-accent selected:font-medium"
          trigger={
            <View
              testID="project-trigger"
              class="h-10 flex-row items-center gap-3 rounded-[8px] px-3 active:bg-sidebar-accent"
            >
              <UiIcon name="folder" size={18} color={token("sidebar-foreground")} />
              <Text
                class="flex-1 text-sm text-sidebar-foreground"
                style={{ numberOfLines: 1 }}
              >
                {activeProjectName()}
              </Text>
              <UiIcon name="chevron-down" size={14} color={token("muted-foreground")} />
            </View>
          }
        />
      </View>

      <View class="mt-4 h-8 flex-row items-center justify-between px-5">
        <Text class="text-[11px] font-semibold text-muted-foreground">
          {props.showArchived() ? "归档" : "会话"}
        </Text>
        <View class="flex-row items-center gap-0.5">
          <If when={Boolean(props.onOpenSearch)}>
            <Button
              testID="global-search-button"
              accessibilityLabel="全局搜索"
              onPress={() => props.onOpenSearch?.()}
              class="h-8 w-8 items-center justify-center rounded-[8px] active:bg-sidebar-accent"
            >
              <UiIcon name="search" size={15} color={token("muted-foreground")} />
            </Button>
          </If>
          <Button
            testID="locked-chats-button"
            accessibilityLabel="锁定会话"
            onPress={props.onOpenLockedChats}
            class="h-8 w-8 items-center justify-center rounded-[8px] active:bg-sidebar-accent"
          >
            <UiIcon name="lock" size={15} color={token("muted-foreground")} />
          </Button>
          <Button
            testID="archived-toggle"
            accessibilityLabel={props.showArchived() ? "返回会话" : "归档箱"}
            onPress={() => {
              closeBatchMode();
              props.onToggleArchived();
            }}
            class={
              props.showArchived()
                ? "h-8 w-8 items-center justify-center rounded-[8px] bg-sidebar-accent"
                : "h-8 w-8 items-center justify-center rounded-[8px] active:bg-sidebar-accent"
            }
          >
            <UiIcon name="archive" size={15} color={token("muted-foreground")} />
          </Button>
          <Button
            testID="session-batch-toggle"
            accessibilityLabel={batchActive() ? "完成批量选择" : "批量选择"}
            onPress={toggleBatchMode}
            class={
              batchActive()
                ? "h-8 w-8 items-center justify-center rounded-[8px] bg-sidebar-accent"
                : "h-8 w-8 items-center justify-center rounded-[8px] active:bg-sidebar-accent"
            }
          >
            <UiIcon
              name={batchActive() ? "x" : "more"}
              size={16}
              color={token("muted-foreground")}
            />
          </Button>
        </View>
      </View>

      <If when={batchActive()}>
        <View
          testID="session-batch-toolbar"
          class="mx-2 mb-1 flex-row items-center gap-2 rounded-xl bg-sidebar-accent px-2.5 py-2"
        >
          <Text testID="session-batch-count" class="flex-1 text-xs text-muted-foreground">
            已选 {selectedMovableIds().length}
          </Text>
          <Button
            testID="session-batch-cancel"
            onPress={closeBatchMode}
            class="rounded-lg px-2 py-1 active:bg-background/70"
          >
            <Text class="text-xs text-sidebar-foreground">取消</Text>
          </Button>
          <Button
            testID="session-batch-move"
            disabled={selectedMovableIds().length === 0}
            onPress={openBatchMove}
            class="rounded-lg bg-primary px-2.5 py-1 active:bg-primary/90 disabled:opacity-40"
          >
            <Text class="text-xs text-primary-foreground">移动</Text>
          </Button>
        </View>
      </If>

      <List
        testID="session-list"
        each={props.sessions().filter((session) => !session.group_chat)}
        keyExtractor={(session) => session.id}
        estimatedItemSize={52}
        style={{ flex: 1 }}
        contentStyle={{ paddingHorizontal: 8, paddingVertical: 4, gap: 2 }}
        empty={
          <View class="px-3 py-2">
            <Text class="text-sm text-muted-foreground">暂无会话</Text>
          </View>
        }
      >
        {(session) => (
          <View
            testID={`session-row-${session().id}`}
            class={
              session().id === props.activeSessionId()
                ? "rounded-[8px] bg-sidebar-accent"
                : "rounded-[8px] active:bg-sidebar-accent/70"
            }
          >
            <View class="min-h-10 flex-row items-center gap-2 px-2">
              <If when={batchActive()}>
                <Checkbox
                  testID={`session-batch-checkbox-${session().id}`}
                  checked={selectedMovableIds().includes(session().id)}
                  onChange={() => toggleBatchSelection(session())}
                  indicatorClass="h-4 w-4 items-center justify-center rounded border border-input checked:border-primary checked:bg-primary"
                  indicator={<Text class="text-xs text-primary-foreground">✓</Text>}
                />
              </If>
              <View class="min-w-0 flex-1">
                <If
                  when={renamingId() === session().id}
                  else={
                    <View
                      testID={`session-title-${session().id}`}
                      onPress={() => {
                        sessionMenuId.set(null);
                        if (batchActive()) {
                          toggleBatchSelection(session());
                        } else {
                          props.onSelectSession(session().id);
                        }
                      }}
                      class="py-2.5 active:opacity-70"
                    >
                      <Text
                        class="text-sm text-sidebar-foreground"
                        style={{ numberOfLines: 1 }}
                      >
                        {session().title || session().id}
                      </Text>
                    </View>
                  }
                >
                  <View class="flex-row items-center gap-1 py-1">
                    <Input
                      testID="rename-input"
                      value={renameDraft()}
                      onChange={({ value }) => renameDraft.set(value)}
                      onSubmit={() => {
                        void commitRename();
                      }}
                      returnKeyType="done"
                      submitBehavior="submit"
                      style={{
                        flex: 1,
                        paddingHorizontal: 8,
                        paddingVertical: 5,
                        borderWidth: 1,
                        borderColor: token("input"),
                        borderRadius: 8,
                      }}
                    />
                    <Button
                      testID="rename-save"
                      onPress={() => {
                        void commitRename();
                      }}
                      class="rounded-lg bg-primary px-2 py-1 active:bg-primary/90"
                    >
                      <Text class="text-xs text-primary-foreground">保存</Text>
                    </Button>
                    <Button
                      testID="rename-cancel"
                      onPress={cancelRename}
                      class="rounded-lg px-2 py-1 active:bg-background/70"
                    >
                      <Text class="text-xs text-sidebar-foreground">取消</Text>
                    </Button>
                  </View>
                </If>
              </View>
              <If when={!batchActive() && renamingId() !== session().id}>
                <Button
                  testID={`session-menu-${session().id}`}
                  accessibilityLabel="会话操作"
                  onPress={() =>
                    sessionMenuId.set(
                      sessionMenuId() === session().id ? null : session().id,
                    )
                  }
                  class="h-8 w-8 items-center justify-center rounded-[8px] active:bg-background/70"
                >
                  <UiIcon name="more" size={17} color={token("muted-foreground")} />
                </Button>
              </If>
            </View>

            <If when={!batchActive() && sessionMenuId() === session().id}>
              <View class="mx-2 mb-2 gap-0.5 rounded-xl border border-sidebar-border bg-popover p-1.5 shadow-lg">
                <Button
                  testID={`session-rename-${session().id}`}
                  onPress={() => {
                    sessionMenuId.set(null);
                    startRename(session());
                  }}
                  class="h-8 flex-row items-center gap-2 rounded-lg px-2 active:bg-accent"
                >
                  <UiIcon name="pencil" size={14} color={token("popover-foreground")} />
                  <Text class="text-xs text-popover-foreground">重命名</Text>
                </Button>
                <Button
                  testID={`session-pin-${session().id}`}
                  onPress={() => {
                    sessionMenuId.set(null);
                    void props.onTogglePin(session());
                  }}
                  class="h-8 flex-row items-center gap-2 rounded-lg px-2 active:bg-accent"
                >
                  <UiIcon name="pin" size={14} color={token("popover-foreground")} />
                  <Text class="text-xs text-popover-foreground">
                    {session().pinned ? "取消置顶" : "置顶"}
                  </Text>
                </Button>
                <Button
                  testID={`session-archive-${session().id}`}
                  onPress={() => {
                    sessionMenuId.set(null);
                    void props.onToggleArchive(session());
                  }}
                  class="h-8 flex-row items-center gap-2 rounded-lg px-2 active:bg-accent"
                >
                  <UiIcon name="archive" size={14} color={token("popover-foreground")} />
                  <Text class="text-xs text-popover-foreground">
                    {session().archived ? "取消归档" : "归档"}
                  </Text>
                </Button>
                <Button
                  testID={`session-move-${session().id}`}
                  onPress={() => {
                    sessionMenuId.set(null);
                    openSingleMove(session());
                  }}
                  class="h-8 flex-row items-center gap-2 rounded-lg px-2 active:bg-accent"
                >
                  <UiIcon name="folder-input" size={14} color={token("popover-foreground")} />
                  <Text class="text-xs text-popover-foreground">移动到项目</Text>
                </Button>
                <If when={!session().group_chat}>
                  <Button
                    testID={`session-lock-${session().id}`}
                    onPress={() => {
                      sessionMenuId.set(null);
                      void props.onLockSession(session());
                    }}
                    class="h-8 flex-row items-center gap-2 rounded-lg px-2 active:bg-accent"
                  >
                    <UiIcon name="lock" size={14} color={token("popover-foreground")} />
                    <Text class="text-xs text-popover-foreground">锁定会话</Text>
                  </Button>
                </If>
                <Button
                  testID={`session-delete-${session().id}`}
                  onPress={() => {
                    sessionMenuId.set(null);
                    void props.onDeleteSession(session());
                  }}
                  class="h-8 flex-row items-center gap-2 rounded-lg px-2 active:bg-destructive/10"
                >
                  <UiIcon name="trash" size={14} color={token("destructive")} />
                  <Text class="text-xs text-destructive">删除</Text>
                </Button>
              </View>
            </If>
          </View>
        )}
      </List>

      <If when={props.hasMoreSessions()}>
        <View class="p-2">
          <Button
            testID="load-more-sessions"
            disabled={props.loadingMoreSessions()}
            onPress={props.onLoadMoreSessions}
            class="h-9 items-center rounded-[8px] px-3 active:bg-sidebar-accent disabled:opacity-40"
          >
            <Text class="text-xs text-muted-foreground">
              {props.loadingMoreSessions() ? "加载中…" : "加载更多会话"}
            </Text>
          </Button>
        </View>
      </If>

      <View
        testID="sidebar-footer"
        class="flex-row items-center gap-1 border-t border-sidebar-border p-2"
      >
        <View class="min-w-0 flex-1">
          <Select
            testID="account-select"
            items={accountItems()}
            value={`account:${props.activeAccountId() ?? ""}`}
            onChange={({ value }) => {
              if (typeof value !== "string") return;
              if (value === ADD_ACCOUNT) {
                props.onAddAccount();
                return;
              }
              if (value === ACTION_ABOUT) {
                updateMessage.set(null);
                aboutOpen.set(true);
                return;
              }
              if (value === ACTION_LOGOUT) {
                props.onLogout?.();
                return;
              }
              if (value === ACTION_QUIT) {
                Application.quit();
                return;
              }
              if (value.startsWith("account:")) {
                const userId = value.slice("account:".length);
                if (userId) props.onSwitchAccount(userId);
              }
            }}
            accessibilityLabel="账号与更多操作"
            popupClass="rounded-xl border border-border bg-popover p-1.5 shadow-lg"
            backdropClass="bg-black/30"
            groupClass="px-2.5 pb-1 pt-2 text-[11px] font-medium text-muted-foreground"
            itemClass="rounded-lg px-2.5 py-2 text-sm text-popover-foreground focus:bg-accent selected:font-medium"
            trigger={
              <View
                testID="account-trigger"
                class="h-10 w-full flex-row items-center gap-2 rounded-[8px] px-2 active:bg-sidebar-accent"
              >
                <View class="h-8 w-8 items-center justify-center rounded-full bg-primary">
                  <Text class="text-xs font-semibold text-primary-foreground">
                    {accountInitial()}
                  </Text>
                </View>
                <View class="min-w-0 flex-1">
                  <Text
                    class="text-xs font-medium text-sidebar-foreground"
                    style={{ numberOfLines: 1 }}
                  >
                    {activeAccountTitle()}
                  </Text>
                  <Text
                    class="text-[10px] text-muted-foreground"
                    style={{ numberOfLines: 1 }}
                  >
                    {activeAccountEmail()}
                  </Text>
                </View>
                <UiIcon
                  name="chevron-down"
                  size={13}
                  color={token("muted-foreground")}
                />
              </View>
            }
          />
        </View>
        <Button
          testID="settings-button"
          accessibilityLabel="设置"
          onPress={props.onOpenSettings}
          class="h-10 w-10 items-center justify-center rounded-[8px] active:bg-sidebar-accent"
        >
          <UiIcon name="settings" size={17} color={token("sidebar-foreground")} />
        </Button>
      </View>

      <If when={aboutOpen()}>
        <Dialog closeOnBackdropPress={true}
          testID="about-dialog"
          open={true}
          onOpenChange={({ open }) => {
            if (!open) {
              aboutOpen.set(false);
              updateMessage.set(null);
              availableUpdate.set(null);
              updateProgress.set(null);
            }
          }}
          animation="fade"
          backdropClass="bg-black/30"
          accessibilityLabel="关于 Lanting"
          class="m-auto w-[420px] gap-4 rounded-xl border border-border bg-popover p-5 shadow-lg"
        >
          <View class="flex-row items-center gap-3">
            <View class="h-11 w-11 items-center justify-center rounded-xl bg-primary">
              <Text class="text-lg font-semibold text-primary-foreground">L</Text>
            </View>
            <View class="gap-0.5">
              <Text class="text-lg font-semibold text-popover-foreground">关于 Lanting</Text>
              <Text class="text-xs text-muted-foreground">
                开源 AI 工作空间 · Rust 服务端 · NSH 客户端
              </Text>
            </View>
          </View>
          <View class="gap-1 rounded-(--radius) border border-border bg-muted/40 p-3">
            <Text class="text-[11px] font-medium text-muted-foreground">当前版本</Text>
            <Text testID="about-version" class="text-sm text-popover-foreground">
              {shellInfo().version
                ? `Lanting ${shellInfo().version} (${shellInfo().build ?? "?"}) · NSH ${shellInfo().nshVersion}`
                : `NSH ${shellInfo().nshVersion}`}
            </Text>
          </View>
          <If when={updateMessage()}>
            {(value) => (
              <View class="rounded-(--radius) border border-primary/30 bg-primary/10 px-3 py-2">
                <Text testID="about-update-message" class="text-xs text-popover-foreground">
                  {value()}
                </Text>
              </View>
            )}
          </If>
          <If when={availableUpdate()}>
            {(update) => (
              <View class="gap-2 rounded-(--radius) border border-border bg-card p-3">
                <Text class="text-sm font-medium text-card-foreground">
                  Lanting {update().version}
                </Text>
                <If when={Boolean(update().notes)}>
                  <Text class="text-xs text-muted-foreground" style={{ numberOfLines: 5 }}>
                    {update().notes}
                  </Text>
                </If>
                <If when={updateProgress() !== null}>
                  <Text class="text-xs text-primary">
                    正在下载 {updateProgress() ?? 0}%
                  </Text>
                </If>
              </View>
            )}
          </If>
          <View class="flex-row justify-end gap-2">
            <If
              when={availableUpdate()}
              else={
                <Button
                  testID="about-check-update"
                  disabled={updateBusy()}
                  onPress={() => {
                    void checkUpdate();
                  }}
                  class="rounded-(--radius) bg-primary px-3 py-2 active:bg-primary/90 disabled:opacity-50"
                >
                  <Text class="text-xs text-primary-foreground">
                    {updateBusy() ? "检查中…" : "检查更新"}
                  </Text>
                </Button>
              }
            >
              <Button
                testID="about-install-update"
                disabled={updateBusy()}
                onPress={() => {
                  void installUpdate();
                }}
                class="rounded-(--radius) bg-primary px-3 py-2 active:bg-primary/90 disabled:opacity-50"
              >
                <Text class="text-xs text-primary-foreground">
                  {updateBusy()
                    ? "正在处理…"
                    : availableUpdate()?.canInstall
                      ? "下载并安装"
                      : "前往下载"}
                </Text>
              </Button>
            </If>
            <Button
              testID="about-close"
              onPress={() => aboutOpen.set(false)}
              class="rounded-(--radius) border border-border px-3 py-2 active:bg-muted"
            >
              <Text class="text-xs text-popover-foreground">关闭</Text>
            </Button>
          </View>
        </Dialog>
      </If>

      <If when={projectDialogOpen()}>
        <Dialog closeOnBackdropPress={true}
          testID="project-dialog"
          open={true}
          onOpenChange={({ open }) => {
            if (!open) closeProjectDialog();
          }}
          animation="fade"
          backdropClass="bg-black/30"
          accessibilityLabel={editingProjectId() ? "编辑项目" : "新建项目"}
          class="m-auto w-96 gap-3 rounded-(--radius) bg-background p-4"
        >
          <Text class="text-base font-semibold text-foreground">
            {editingProjectId() ? "编辑项目" : "新建项目"}
          </Text>
          <Input
            testID="project-name-input"
            value={projectName()}
            onChange={({ value }) => projectName.set(value)}
            placeholder="项目名称"
            style={fieldStyle()}
          />
          <View class="gap-1">
            <Text class="text-xs text-muted-foreground">项目来源</Text>
            <Select
              testID="project-source-select"
              items={projectSourceItems}
              value={projectSource()}
              onChange={({ value }) => {
                const next: ProjectSource =
                  value === "local" || value === "git" ? value : "none";
                projectSource.set(next);
                projectSourceMessage.set(null);
                if (next === "git" && !projectName().trim() && projectRepositoryUrl()) {
                  projectName.set(repositoryName(projectRepositoryUrl()));
                }
                if (next === "local" && !projectName().trim() && projectLocalPath()) {
                  projectName.set(folderName(projectLocalPath()));
                }
              }}
              accessibilityLabel="项目来源"
              popupClass="rounded-(--radius) border border-border bg-popover p-1 shadow-md"
              backdropClass="bg-black/30"
              itemClass="rounded-(--radius) px-2 py-1.5 text-sm text-popover-foreground focus:bg-accent selected:font-medium"
              trigger={
                <View class="flex-row items-center justify-between gap-2 rounded-(--radius) border border-input bg-background px-2 py-2 active:bg-accent">
                  <Text class="text-sm text-foreground">
                    {projectSource() === "local"
                      ? "本机文件夹"
                      : projectSource() === "git"
                        ? "Git 仓库"
                        : "不关联"}
                  </Text>
                  <Text class="text-xs text-muted-foreground">▾</Text>
                </View>
              }
            />
          </View>
          <If when={projectSource() === "local"}>
            <View class="gap-1">
              <View class="flex-row items-center gap-1.5">
                <Input
                  testID="project-local-path-input"
                  value={projectLocalPath()}
                  onChange={({ value }) => {
                    projectLocalPath.set(value);
                  }}
                  placeholder="本机文件夹绝对路径"
                  autoCapitalize="none"
                  autoCorrect={false}
                  style={fieldStyle()}
                />
                <Button
                  testID="project-pick-folder"
                  disabled={!isNativeDesktop()}
                  onPress={pickLocalProjectFolder}
                  class="rounded-(--radius) border border-border px-3 py-2 active:bg-muted disabled:opacity-40"
                >
                  <Text class="text-xs text-foreground">选择</Text>
                </Button>
              </View>
              <Text class="text-[11px] text-muted-foreground">
                {isNativeDesktop()
                  ? "文件夹仅保存在当前设备，不会同步给其他成员。"
                  : "仅桌面客户端支持选择本机文件夹。"}
              </Text>
            </View>
          </If>
          <If when={projectSource() === "git"}>
            <Input
              testID="project-repository-url-input"
              value={projectRepositoryUrl()}
              onChange={({ value }) => {
                projectRepositoryUrl.set(value);
              }}
              placeholder="https://github.com/org/repo 或 git@host:org/repo.git"
              autoCapitalize="none"
              autoCorrect={false}
              style={fieldStyle()}
            />
          </If>
          <If when={projectSourceMessage()}>
            {(text) => (
              <Text testID="project-source-message" class="text-xs text-destructive">
                {text()}
              </Text>
            )}
          </If>
          <Input
            testID="project-instructions-input"
            value={projectInstructions()}
            onChange={({ value }) => projectInstructions.set(value)}
            placeholder="Instructions（可选）"
            style={fieldStyle()}
          />
          <View class="flex-row items-center gap-2">
            <View class="flex-1">
              <Select
                testID="project-visibility-select"
                items={projectVisibilityItems}
                value={projectVisibility()}
                onChange={({ value }) =>
                  projectVisibility.set(value === "private" ? "private" : "space")
                }
                accessibilityLabel="项目可见范围"
                popupClass="rounded-(--radius) border border-border bg-popover p-1 shadow-md"
                backdropClass="bg-black/30"
                itemClass="rounded-(--radius) px-2 py-1.5 text-sm text-popover-foreground focus:bg-accent selected:font-medium"
                trigger={
                  <View class="flex-row items-center justify-between gap-2 rounded-(--radius) border border-input bg-background px-2 py-2 active:bg-accent">
                    <Text class="text-sm text-foreground">
                      {projectVisibility() === "private"
                        ? "仅协作者可见"
                        : "空间成员可见"}
                    </Text>
                    <Text class="text-xs text-muted-foreground">▾</Text>
                  </View>
                }
              />
            </View>
            <If when={editingProjectId()}>
              <Button
                testID="project-members"
                onPress={manageProjectMembers}
                class="rounded-(--radius) border border-border px-3 py-2 active:bg-muted"
              >
                <Text class="text-sm text-foreground">成员</Text>
              </Button>
            </If>
          </View>
          <View class="flex-row justify-end gap-2">
            <Button
              testID="project-cancel"
              onPress={closeProjectDialog}
              class="rounded-(--radius) border border-border px-3 py-1.5 active:bg-muted"
            >
              <Text class="text-sm text-foreground">取消</Text>
            </Button>
            <If
              when={editingProjectId()}
              else={
                <Button
                  testID="project-create"
                  onPress={() => {
                    void submitProject();
                  }}
                  disabled={!projectCanSubmit()}
                  class="rounded-(--radius) bg-primary px-3 py-1.5 active:bg-primary/90 disabled:opacity-50"
                >
                  <Text class="text-sm text-primary-foreground">创建</Text>
                </Button>
              }
            >
              <Button
                testID="project-share"
                onPress={shareProject}
                class="rounded-(--radius) border border-border px-3 py-1.5 active:bg-muted"
              >
                <Text class="text-sm text-foreground">分享</Text>
              </Button>
              <Button
                testID="project-delete"
                onPress={() => {
                  void removeProject();
                }}
                class="rounded-(--radius) border border-destructive/40 px-3 py-1.5 active:bg-destructive/10"
              >
                <Text class="text-sm text-destructive">删除</Text>
              </Button>
              <Button
                testID="project-save"
                onPress={() => {
                  void submitProject();
                }}
                disabled={!projectCanSubmit()}
                class="rounded-(--radius) bg-primary px-3 py-1.5 active:bg-primary/90 disabled:opacity-50"
              >
                <Text class="text-sm text-primary-foreground">保存</Text>
              </Button>
            </If>
          </View>
        </Dialog>
      </If>

      <If when={importDialogOpen()}>
        <Dialog closeOnBackdropPress={true}
          testID="import-share-dialog"
          open={true}
          onOpenChange={({ open }) => {
            if (!open) closeImportDialog();
          }}
          animation="fade"
          backdropClass="bg-black/30"
          accessibilityLabel="导入分享"
          class="m-auto w-96 gap-3 rounded-(--radius) bg-background p-4"
        >
          <Text class="text-base font-semibold text-foreground">导入分享</Text>
          <Input
            testID="import-share-input"
            value={importInput()}
            onChange={({ value }) => importInput.set(value)}
            placeholder="粘贴会话、项目或画布分享链接"
            autoCapitalize="none"
            autoCorrect={false}
            style={fieldStyle()}
          />
          <View class="flex-row justify-end gap-2">
            <Button
              testID="import-share-cancel"
              onPress={closeImportDialog}
              disabled={importBusy()}
              class="rounded-(--radius) border border-border px-3 py-1.5 active:bg-muted disabled:opacity-50"
            >
              <Text class="text-sm text-foreground">取消</Text>
            </Button>
            <Button
              testID="import-share-confirm"
              onPress={() => {
                void submitImport();
              }}
              disabled={importBusy() || importInput().trim().length === 0}
              class="rounded-(--radius) bg-primary px-3 py-1.5 active:bg-primary/90 disabled:opacity-50"
            >
              <Text class="text-sm text-primary-foreground">
                {importBusy() ? "导入中…" : "导入"}
              </Text>
            </Button>
          </View>
        </Dialog>
      </If>

      <If when={moveDialogOpen()}>
        <Dialog closeOnBackdropPress={true}
          testID="session-move-dialog"
          open={true}
          onOpenChange={({ open }) => {
            if (!open) closeMoveDialog();
          }}
          animation="fade"
          backdropClass="bg-black/30"
          accessibilityLabel="移动会话"
          class="m-auto gap-3 rounded-(--radius) bg-background p-4"
          style={{ width: props.narrow() ? 272 : 320 }}
        >
          <Text
            class="text-base font-semibold text-foreground"
            style={{ numberOfLines: 1 }}
          >
            {moveDialogTitle()}
          </Text>
          <Select
            testID="session-move-project-select"
            items={moveProjectItems()}
            value={moveTargetProjectId() ?? NO_PROJECT}
            onChange={({ value }) =>
              moveTargetProjectId.set(value === NO_PROJECT || value === null ? null : value)
            }
            accessibilityLabel="目标项目"
            popupClass="rounded-(--radius) border border-border bg-popover p-1 shadow-md"
            backdropClass="bg-black/30"
            itemClass="rounded-(--radius) px-2 py-1.5 text-sm text-popover-foreground focus:bg-accent selected:font-medium"
            trigger={
              <View
                testID="session-move-project-trigger"
                class="flex-row items-center justify-between gap-2 rounded-(--radius) border border-input bg-background px-2 py-2 active:bg-accent"
              >
                <Text
                  class="flex-1 text-sm text-foreground"
                  style={{ numberOfLines: 1 }}
                >
                  {moveTargetProjectName()}
                </Text>
                <Text class="text-xs text-muted-foreground">▾</Text>
              </View>
            }
          />
          <View class="flex-row justify-end gap-2">
            <Button
              testID="session-move-cancel"
              onPress={closeMoveDialog}
              disabled={moveBusy()}
              class="rounded-(--radius) border border-border px-3 py-1.5 active:bg-muted disabled:opacity-50"
            >
              <Text class="text-sm text-foreground">取消</Text>
            </Button>
            <Button
              testID="session-move-confirm"
              onPress={() => {
                void submitMove();
              }}
              disabled={moveBusy()}
              class="rounded-(--radius) bg-primary px-3 py-1.5 active:bg-primary/90 disabled:opacity-50"
            >
              <Text class="text-sm text-primary-foreground">
                {moveBusy() ? "移动中…" : "移动"}
              </Text>
            </Button>
          </View>
        </Dialog>
      </If>
    </View>
  );
}
