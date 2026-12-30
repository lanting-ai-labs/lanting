import { List, signal, Text, token, View } from "nsh";
import type { Accessor } from "nsh";
import { Button, Checkbox, Dialog, Input, Select } from "nsh/base";
import type { SelectItem } from "nsh/base";
import { Application } from "nsh/desktop";

import { listMembers } from "../api";
import type { Member, Project, Session } from "../api";
import type { StoredAccount } from "../vault";
import { UiIcon } from "./UiIcon";

const ALL_PROJECTS = "__all__";
const NO_PROJECT = "__none__";
const projectVisibilityItems: SelectItem[] = [
  { value: "space", title: "空间成员可见" },
  { value: "private", title: "仅协作者可见" },
];

const fieldStyle = () => ({
  paddingHorizontal: 10,
  paddingVertical: 10,
  borderWidth: 1,
  borderColor: token("input"),
  borderRadius: 12,
});

export interface SessionSidebarProps {
  sessions: Accessor<Session[]>;
  activeSessionId: Accessor<string | null>;
  projects: Accessor<Project[]>;
  activeProjectId: Accessor<string | null>;
  showArchived: Accessor<boolean>;
  searchQuery: Accessor<string>;
  accounts: Accessor<StoredAccount[]>;
  activeAccountId: Accessor<string | null>;
  narrow: Accessor<boolean>;
  onSelectSession: (id: string) => void;
  onNewSession: () => void;
  onNewTemporarySession: () => void;
  onOpenSpace?: () => void;
  onOpenLockedChats: () => void;
  onCreateGroupChat: (title: string, userIds: string[]) => Promise<boolean>;
  onImportShare: (input: string) => Promise<boolean>;
  onRenameSession: (id: string, title: string) => Promise<void>;
  onTogglePin: (session: Session) => Promise<void>;
  onToggleArchive: (session: Session) => Promise<void>;
  onLockSession: (session: Session) => Promise<void>;
  onDeleteSession: (session: Session) => Promise<void>;
  onMoveSessions: (ids: string[], projectId: string | null) => Promise<boolean>;
  onSearchChange: (query: string) => void;
  onOpenSearch?: () => void;
  onOpenSettings: () => void;
  onSwitchAccount: (userId: string) => void;
  onAddAccount: () => void;
  onToggleArchived: () => void;
  onSelectProject: (projectId: string | null) => void;
  onCreateProject: (
    name: string,
    instructions: string,
    visibility: "space" | "private",
  ) => Promise<boolean>;
  onUpdateProject: (
    id: string,
    name: string,
    instructions: string,
    visibility: "space" | "private",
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
  const groupDialogOpen = signal(false);
  const groupTitle = signal("");
  const groupMembers = signal<Member[]>([]);
  const selectedMembers = signal<string[]>([]);
  const groupBusy = signal(false);
  const importDialogOpen = signal(false);
  const importInput = signal("");
  const importBusy = signal(false);
  const sessionMenuId = signal<string | null>(null);

  const accountItems = (): SelectItem[] => [
    ...props.accounts().map((account) => ({
      value: account.user_id,
      title: `${account.display_name || account.email} · ${account.email}`,
    })),
    { value: "__add__", title: "添加账号…" },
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
    `${props.activeProjectId() ?? ""}\u0000${props.showArchived() ? "1" : "0"}\u0000${props.searchQuery().trim()}`;

  const batchActive = (): boolean =>
    batchMode() && batchScope() === currentSessionListScope();

  const selectedMovableIds = (): string[] => {
    if (!batchActive()) return [];
    const visible = new Set(
      props
        .sessions()
        .filter((session) => !session.temporary)
        .map((session) => session.id),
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
    if (session.temporary || !batchActive()) return;
    selectedBatchIds.update((ids) =>
      ids.includes(session.id)
        ? ids.filter((id) => id !== session.id)
        : [...ids, session.id],
    );
  };

  const openSingleMove = (session: Session): void => {
    if (session.temporary) return;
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
    const name = projectName().trim();
    if (!name) return;
    const id = editingProjectId();
    const ok = id
      ? await props.onUpdateProject(
          id,
          name,
          projectInstructions().trim(),
          projectVisibility(),
        )
      : await props.onCreateProject(
          name,
          projectInstructions().trim(),
          projectVisibility(),
        );
    if (!ok) return;
    projectName.set("");
    projectInstructions.set("");
    projectVisibility.set("space");
    editingProjectId.set(null);
    projectDialogOpen.set(false);
  };

  const openCreateProject = (): void => {
    editingProjectId.set(null);
    projectName.set("");
    projectInstructions.set("");
    projectVisibility.set("space");
    projectDialogOpen.set(true);
  };

  const openEditProject = (): void => {
    const project = props.projects().find((item) => item.id === props.activeProjectId());
    if (!project) return;
    editingProjectId.set(project.id);
    projectName.set(project.name);
    projectInstructions.set(project.instructions ?? "");
    projectVisibility.set(project.visibility ?? "space");
    projectDialogOpen.set(true);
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

  const openGroupDialog = async (): Promise<void> => {
    groupDialogOpen.set(true);
    groupTitle.set("群聊");
    selectedMembers.set([]);
    try {
      groupMembers.set(await listMembers());
    } catch {
      groupMembers.set([]);
    }
  };

  const closeGroupDialog = (): void => {
    groupDialogOpen.set(false);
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

  const toggleGroupMember = (userId: string): void => {
    selectedMembers.update((list) =>
      list.includes(userId) ? list.filter((id) => id !== userId) : [...list, userId],
    );
  };

  const submitGroupChat = async (): Promise<void> => {
    if (!groupTitle().trim()) return;
    groupBusy.set(true);
    const ok = await props.onCreateGroupChat(groupTitle().trim(), selectedMembers());
    groupBusy.set(false);
    if (ok) closeGroupDialog();
  };

  return (
    <View
      class={
        props.narrow()
          ? "flex-1 bg-sidebar"
          : "w-[260px] border-r border-sidebar-border bg-sidebar"
      }
    >
      <View class="h-14 flex-row items-center justify-between px-4">
        <Text class="text-[20px] font-semibold text-sidebar-foreground">Lanting</Text>
        <If when={props.narrow()}>
          <Button
            testID="mobile-sidebar-close"
            accessibilityLabel="关闭边栏"
            onPress={() => props.onCloseSidebar?.()}
            class="h-9 w-9 items-center justify-center rounded-[10px] active:bg-sidebar-accent"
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
          class="h-10 flex-row items-center gap-3 rounded-[10px] px-3 active:bg-sidebar-accent"
        >
          <UiIcon name="square-pen" size={18} color={token("sidebar-foreground")} />
          <Text class="text-sm font-medium text-sidebar-foreground">新会话</Text>
        </Button>

        <View class="h-10 flex-row items-center gap-3 rounded-[10px] px-3 active:bg-sidebar-accent">
          <UiIcon name="search" size={18} color={token("sidebar-foreground")} />
          <Input
            testID="session-search"
            value={props.searchQuery()}
            onChange={({ value }) => {
              closeBatchMode();
              props.onSearchChange(value);
            }}
            placeholder="搜索会话"
            autoCapitalize="none"
            autoCorrect={false}
            returnKeyType="search"
            style={{
              flex: 1,
              paddingVertical: 0,
              borderWidth: 0,
              backgroundColor: "transparent",
              color: token("sidebar-foreground"),
            }}
          />
        </View>

        <If when={Boolean(props.onOpenSpace)}>
          <Button
            testID="open-space"
            accessibilityLabel="Space"
            onPress={props.onOpenSpace}
            class="h-10 flex-row items-center gap-3 rounded-[10px] px-3 active:bg-sidebar-accent"
          >
            <UiIcon name="library" size={18} color={token("sidebar-foreground")} />
            <Text class="text-sm text-sidebar-foreground">Space</Text>
          </Button>
        </If>
        <Button
          testID="new-temporary-session"
          accessibilityLabel="临时会话"
          onPress={props.onNewTemporarySession}
          class="h-10 flex-row items-center gap-3 rounded-[10px] px-3 active:bg-sidebar-accent"
        >
          <UiIcon name="clock" size={18} color={token("sidebar-foreground")} />
          <Text class="text-sm text-sidebar-foreground">临时会话</Text>
        </Button>
        <Button
          testID="new-group-chat"
          accessibilityLabel="群聊"
          onPress={() => {
            void openGroupDialog();
          }}
          class="h-10 flex-row items-center gap-3 rounded-[10px] px-3 active:bg-sidebar-accent"
        >
          <UiIcon name="users" size={18} color={token("sidebar-foreground")} />
          <Text class="text-sm text-sidebar-foreground">群聊</Text>
        </Button>
        <Button
          testID="import-share"
          accessibilityLabel="导入分享"
          onPress={openImportDialog}
          class="h-10 flex-row items-center gap-3 rounded-[10px] px-3 active:bg-sidebar-accent"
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
              class="h-10 flex-row items-center gap-3 rounded-[10px] px-3 active:bg-sidebar-accent"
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
        each={props.sessions()}
        keyExtractor={(session) => session.id}
        estimatedItemSize={52}
        style={{ flex: 1 }}
        contentStyle={{ paddingHorizontal: 8, paddingVertical: 4, gap: 2 }}
        empty={
          <View class="px-3 py-2">
            <Text class="text-sm text-muted-foreground">
              {props.searchQuery().trim().length > 0 ? "没有匹配的会话" : "暂无会话"}
            </Text>
          </View>
        }
      >
        {(session) => (
          <View
            testID={`session-row-${session().id}`}
            class={
              session().id === props.activeSessionId()
                ? "rounded-[10px] bg-sidebar-accent"
                : "rounded-[10px] active:bg-sidebar-accent/70"
            }
          >
            <View class="min-h-10 flex-row items-center gap-2 px-2">
              <If when={batchActive()}>
                <Checkbox
                  testID={`session-batch-checkbox-${session().id}`}
                  checked={selectedMovableIds().includes(session().id)}
                  disabled={session().temporary}
                  onChange={() => toggleBatchSelection(session())}
                  class={session().temporary ? "opacity-40" : ""}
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
                        {session().temporary ? "临时 · " : ""}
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
                <If when={!session().temporary}>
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
                </If>
                <If when={!session().group_chat && !session().temporary}>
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
            class="h-9 items-center rounded-[10px] px-3 active:bg-sidebar-accent disabled:opacity-40"
          >
            <Text class="text-xs text-muted-foreground">
              {props.loadingMoreSessions() ? "加载中…" : "加载更多会话"}
            </Text>
          </Button>
        </View>
      </If>

      <View
        testID="sidebar-footer"
        class="gap-1 border-t border-sidebar-border p-2"
      >
        <Select
          testID="account-select"
          items={accountItems()}
          value={props.activeAccountId() ?? ""}
          onChange={({ value }) => {
            if (value === "__add__") {
              props.onAddAccount();
              return;
            }
            if (typeof value === "string" && value) {
              props.onSwitchAccount(value);
            }
          }}
          accessibilityLabel="账号"
          popupClass="rounded-xl border border-border bg-popover p-1.5 shadow-lg"
          backdropClass="bg-black/30"
          itemClass="rounded-lg px-2.5 py-2 text-sm text-popover-foreground focus:bg-accent selected:font-medium"
          trigger={
            <View
              testID="account-trigger"
              class="flex-row items-center gap-2 rounded-[10px] px-2 py-1.5 active:bg-sidebar-accent"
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
                  账号：{activeAccountTitle()}
                </Text>
                <Text class="text-[10px] text-muted-foreground">
                  {props.accounts().find((item) => item.user_id === props.activeAccountId())
                    ?.email ?? "当前账号"}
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
        <View class="flex-row items-center gap-1">
          <Button
            testID="settings-button"
            accessibilityLabel="设置"
            onPress={props.onOpenSettings}
            class="h-9 flex-1 flex-row items-center justify-center gap-2 rounded-[10px] active:bg-sidebar-accent"
          >
            <UiIcon name="settings" size={16} color={token("sidebar-foreground")} />
            <Text class="text-xs text-sidebar-foreground">设置</Text>
          </Button>
          <Button
            testID="quit-app-button"
            accessibilityLabel="退出应用"
            onPress={() => Application.quit()}
            class="h-9 flex-row items-center justify-center gap-1.5 rounded-[10px] px-3 active:bg-sidebar-accent"
          >
            <UiIcon name="power" size={15} color={token("muted-foreground")} />
            <Text class="text-xs text-muted-foreground">退出</Text>
          </Button>
        </View>
      </View>

      <If when={projectDialogOpen()}>
        <Dialog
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
                  disabled={projectName().trim().length === 0}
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
                disabled={projectName().trim().length === 0}
                class="rounded-(--radius) bg-primary px-3 py-1.5 active:bg-primary/90 disabled:opacity-50"
              >
                <Text class="text-sm text-primary-foreground">保存</Text>
              </Button>
            </If>
          </View>
        </Dialog>
      </If>

      <If when={groupDialogOpen()}>
        <Dialog
          testID="group-chat-dialog"
          open={true}
          onOpenChange={({ open }) => {
            if (!open) closeGroupDialog();
          }}
          animation="fade"
          backdropClass="bg-black/30"
          accessibilityLabel="新建群聊"
          class="m-auto w-96 gap-3 rounded-(--radius) bg-background p-4"
        >
          <Text class="text-base font-semibold text-foreground">新建群聊</Text>
          <Input
            testID="group-chat-title"
            value={groupTitle()}
            onChange={({ value }) => groupTitle.set(value)}
            placeholder="群聊名称"
            style={fieldStyle()}
          />
          <View class="gap-1">
            <Text class="text-xs text-muted-foreground">选择成员</Text>
            <Each of={groupMembers()} key={(member) => member.user_id}>
              {(member) => (
                <Checkbox
                  testID={`group-member-${member().user_id}`}
                  checked={selectedMembers().includes(member().user_id)}
                  onChange={() => toggleGroupMember(member().user_id)}
                  class="flex-row items-center gap-2 py-1"
                  indicatorClass="h-4 w-4 items-center justify-center rounded border border-input checked:border-primary checked:bg-primary"
                  indicator={<Text class="text-xs text-primary-foreground">✓</Text>}
                >
                  <Text class="text-sm text-foreground">
                    {member().display_name || member().email}
                  </Text>
                </Checkbox>
              )}
            </Each>
          </View>
          <View class="flex-row justify-end gap-2">
            <Button
              testID="group-chat-cancel"
              onPress={closeGroupDialog}
              class="rounded-(--radius) border border-border px-3 py-1.5 active:bg-muted"
            >
              <Text class="text-sm text-foreground">取消</Text>
            </Button>
            <Button
              testID="group-chat-create"
              onPress={() => {
                void submitGroupChat();
              }}
              disabled={groupBusy() || groupTitle().trim().length === 0}
              class="rounded-(--radius) bg-primary px-3 py-1.5 active:bg-primary/90 disabled:opacity-50"
            >
              <Text class="text-sm text-primary-foreground">创建群聊</Text>
            </Button>
          </View>
        </Dialog>
      </If>

      <If when={importDialogOpen()}>
        <Dialog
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
        <Dialog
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
