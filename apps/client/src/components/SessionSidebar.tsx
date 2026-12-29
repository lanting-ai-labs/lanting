import { List, signal, Text, View } from "nsh";
import type { Accessor } from "nsh";
import { Button, Checkbox, Dialog, Input, Select } from "nsh/base";
import type { SelectItem } from "nsh/base";

import { listMembers } from "../api";
import type { Member, Project, Session } from "../api";

const ALL_PROJECTS = "__all__";
const projectVisibilityItems: SelectItem[] = [
  { value: "space", title: "空间成员可见" },
  { value: "private", title: "仅协作者可见" },
];

const fieldStyle = {
  paddingHorizontal: 10,
  paddingVertical: 8,
  borderWidth: 1,
  borderColor: "#d0d7de",
  borderRadius: 8,
};

export interface SessionSidebarProps {
  sessions: Accessor<Session[]>;
  activeSessionId: Accessor<string | null>;
  projects: Accessor<Project[]>;
  activeProjectId: Accessor<string | null>;
  showArchived: Accessor<boolean>;
  searchQuery: Accessor<string>;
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
  onSearchChange: (query: string) => void;
  onOpenSearch?: () => void;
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
}

export function SessionSidebar(props: SessionSidebarProps) {
  const renamingId = signal<string | null>(null);
  const renameDraft = signal("");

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

  const projectItems = (): SelectItem[] => [
    { value: ALL_PROJECTS, title: "全部项目" },
    ...props.projects().map((project) => ({ value: project.id, title: project.name })),
  ];

  const activeProjectName = (): string => {
    const id = props.activeProjectId();
    if (!id) return "全部项目";
    const found = props.projects().find((project) => project.id === id);
    return found ? found.name : id;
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
    <View class={props.narrow() ? "flex-1 bg-muted/30" : "w-64 border-r border-border bg-muted/30"}>
      <View class="flex-row items-center justify-between px-3 py-3">
        <Text class="text-base font-semibold text-foreground">会话</Text>
        <View class="flex-row items-center gap-1">
          <If when={Boolean(props.onOpenSpace)}>
            <Button
              testID="open-space"
              onPress={props.onOpenSpace}
              class="rounded-(--radius) border border-border bg-background px-2 py-1.5 active:bg-muted"
            >
              <Text class="text-xs text-foreground">Space</Text>
            </Button>
          </If>
          <Button
            testID="new-temporary-session"
            onPress={props.onNewTemporarySession}
            class="rounded-(--radius) border border-border bg-background px-2 py-1.5 active:bg-muted"
          >
            <Text class="text-xs text-foreground">临时</Text>
          </Button>
          <Button
            testID="new-group-chat"
            onPress={() => {
              void openGroupDialog();
            }}
            class="rounded-(--radius) border border-border bg-background px-2 py-1.5 active:bg-muted"
          >
            <Text class="text-xs text-foreground">群聊</Text>
          </Button>
          <Button
            testID="import-share"
            onPress={openImportDialog}
            class="rounded-(--radius) border border-border bg-background px-2 py-1.5 active:bg-muted"
          >
            <Text class="text-xs text-foreground">导入</Text>
          </Button>
          <Button
            testID="new-session"
            onPress={props.onNewSession}
            class="rounded-(--radius) bg-primary px-3 py-1.5 active:bg-primary/90"
          >
            <Text class="text-sm text-primary-foreground">新会话</Text>
          </Button>
        </View>
      </View>

      <View class="flex-row items-center gap-2 px-2 pb-1">
        <View class="flex-1">
          <Select
            testID="project-select"
            items={projectItems()}
            value={props.activeProjectId() ?? ALL_PROJECTS}
            onChange={({ value }) =>
              props.onSelectProject(value === ALL_PROJECTS || value === null ? null : value)
            }
            accessibilityLabel="项目"
            popupClass="rounded-(--radius) border border-border bg-popover p-1 shadow-md"
            backdropClass="bg-black/30"
            itemClass="rounded-(--radius) px-2 py-1.5 text-sm text-popover-foreground focus:bg-accent selected:font-medium"
            trigger={
              <View
                testID="project-trigger"
                class="flex-row items-center justify-between gap-2 rounded-(--radius) border border-input bg-background px-2 py-1.5 active:bg-accent"
              >
                <Text class="text-sm text-foreground" style={{ numberOfLines: 1 }}>
                  {activeProjectName()}
                </Text>
                <Text class="text-xs text-muted-foreground">▾</Text>
              </View>
            }
          />
        </View>
        <Button
          testID="new-project"
          onPress={openCreateProject}
          class="rounded-(--radius) border border-border bg-background px-2 py-1.5 active:bg-muted"
        >
          <Text class="text-sm text-foreground">新建</Text>
        </Button>
        <If when={props.activeProjectId()}>
          <Button
            testID="edit-project"
            onPress={openEditProject}
            class="rounded-(--radius) border border-border bg-background px-2 py-1.5 active:bg-muted"
          >
            <Text class="text-sm text-foreground">编辑</Text>
          </Button>
        </If>
      </View>

      <View class="flex-row items-center gap-2 px-2 pb-2">
        <Input
          testID="session-search"
          value={props.searchQuery()}
          onChange={({ value }) => props.onSearchChange(value)}
          placeholder="搜索会话"
          autoCapitalize="none"
          autoCorrect={false}
          returnKeyType="search"
          style={{ flex: 1, paddingHorizontal: 8, paddingVertical: 6, borderWidth: 1, borderColor: "#d0d7de", borderRadius: 6 }}
        />
        <If when={Boolean(props.onOpenSearch)}>
          <Button
            testID="global-search-button"
            onPress={() => props.onOpenSearch?.()}
            class="rounded-(--radius) border border-border bg-background px-2 py-1.5 active:bg-muted"
          >
            <Text class="text-xs text-foreground">全局</Text>
          </Button>
        </If>
        <Button
          testID="locked-chats-button"
          onPress={props.onOpenLockedChats}
          class="rounded-(--radius) border border-border bg-background px-2 py-1.5 active:bg-muted"
        >
          <Text class="text-xs text-foreground">锁定</Text>
        </Button>
        <Button
          testID="archived-toggle"
          onPress={props.onToggleArchived}
          class={
            props.showArchived()
              ? "rounded-(--radius) bg-primary/10 px-2 py-1.5 active:bg-primary/20"
              : "rounded-(--radius) border border-border bg-background px-2 py-1.5 active:bg-muted"
          }
        >
          <Text class="text-xs text-foreground">{props.showArchived() ? "返回" : "归档箱"}</Text>
        </Button>
      </View>

      <List
        testID="session-list"
        each={props.sessions()}
        keyExtractor={(session) => session.id}
        estimatedItemSize={76}
        style={{ flex: 1 }}
        empty={
          <View class="p-3">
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
                ? "gap-1 bg-primary/10 px-2 py-1.5"
                : "gap-1 px-2 py-1.5"
            }
          >
            <If
              when={renamingId() === session().id}
              else={
                <View
                  testID={`session-title-${session().id}`}
                  onPress={() => props.onSelectSession(session().id)}
                  class="px-1 py-1 active:bg-muted"
                >
                  <Text class="text-sm text-foreground" style={{ numberOfLines: 1 }}>
                    {session().temporary ? "临时 · " : ""}
                    {session().title || session().id}
                  </Text>
                </View>
              }
            >
              <View class="flex-row items-center gap-1">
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
                    borderColor: "#d0d7de",
                    borderRadius: 6,
                  }}
                />
                <Button
                  testID="rename-save"
                  onPress={() => {
                    void commitRename();
                  }}
                  class="rounded-(--radius) bg-primary px-2 py-1 active:bg-primary/90"
                >
                  <Text class="text-xs text-primary-foreground">保存</Text>
                </Button>
                <Button
                  testID="rename-cancel"
                  onPress={cancelRename}
                  class="rounded-(--radius) border border-border px-2 py-1 active:bg-muted"
                >
                  <Text class="text-xs text-foreground">取消</Text>
                </Button>
              </View>
            </If>

            <View class="flex-row flex-wrap items-center gap-1 px-1">
              <Button
                testID={`session-rename-${session().id}`}
                onPress={() => startRename(session())}
                class="rounded-(--radius) px-1.5 py-0.5 active:bg-muted"
              >
                <Text class="text-xs text-muted-foreground">重命名</Text>
              </Button>
              <Button
                testID={`session-pin-${session().id}`}
                onPress={() => {
                  void props.onTogglePin(session());
                }}
                class="rounded-(--radius) px-1.5 py-0.5 active:bg-muted"
              >
                <Text class="text-xs text-muted-foreground">
                  {session().pinned ? "取消置顶" : "置顶"}
                </Text>
              </Button>
              <Button
                testID={`session-archive-${session().id}`}
                onPress={() => {
                  void props.onToggleArchive(session());
                }}
                class="rounded-(--radius) px-1.5 py-0.5 active:bg-muted"
              >
                <Text class="text-xs text-muted-foreground">
                  {session().archived ? "取消归档" : "归档"}
                </Text>
              </Button>
              <If when={!session().group_chat && !session().temporary}>
                <Button
                  testID={`session-lock-${session().id}`}
                  onPress={() => {
                    void props.onLockSession(session());
                  }}
                  class="rounded-(--radius) px-1.5 py-0.5 active:bg-muted"
                >
                  <Text class="text-xs text-muted-foreground">锁定</Text>
                </Button>
              </If>
              <Button
                testID={`session-delete-${session().id}`}
                onPress={() => {
                  void props.onDeleteSession(session());
                }}
                class="rounded-(--radius) px-1.5 py-0.5 active:bg-muted"
              >
                <Text class="text-xs text-destructive">删除</Text>
              </Button>
            </View>
          </View>
        )}
      </List>

      <If when={props.hasMoreSessions()}>
        <View class="border-t border-border p-2">
          <Button
            testID="load-more-sessions"
            disabled={props.loadingMoreSessions()}
            onPress={props.onLoadMoreSessions}
            class="items-center rounded-(--radius) border border-border bg-background px-3 py-1.5 active:bg-muted disabled:opacity-50"
          >
            <Text class="text-xs text-foreground">
              {props.loadingMoreSessions() ? "加载中…" : "加载更多会话"}
            </Text>
          </Button>
        </View>
      </If>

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
            style={fieldStyle}
          />
          <Input
            testID="project-instructions-input"
            value={projectInstructions()}
            onChange={({ value }) => projectInstructions.set(value)}
            placeholder="Instructions（可选）"
            style={fieldStyle}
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
            style={fieldStyle}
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
            style={fieldStyle}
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
    </View>
  );
}
