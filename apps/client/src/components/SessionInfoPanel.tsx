import { Scroll, effect, signal, Text, token, View } from "nsh";
import type { Accessor } from "nsh";
import { Button } from "nsh/base";

import {
  listArtifacts,
  listLocalWorkspaceFiles,
  readLocalWorkspaceFile,
} from "../api";
import type { Artifact, FsListing, Goal, Plan } from "../api";
import { describeError, type ChatMessage } from "../format";
import { changedFilesFromMessages } from "../session-insights";
import { UiIcon } from "./UiIcon";

export interface SessionInfoPanelProps {
  open: Accessor<boolean>;
  narrow: Accessor<boolean>;
  sessionId: Accessor<string | null>;
  sessionTitle: Accessor<string | null>;
  messages: Accessor<ChatMessage[]>;
  plans: Accessor<Plan[]>;
  goals: Accessor<Goal[]>;
  onClose: () => void;
  onOpenPlanGoal: () => void;
  onOpenArtifact: (artifact: Artifact) => void;
}

type PanelTab = "summary" | "files";
type FileMode = "changed" | "all";

function planStatus(plan: Plan): string {
  return plan.status === "confirmed" ? "已确认" : "草稿";
}

function goalStatus(goal: Goal): string {
  switch (goal.status) {
    case "active":
      return "进行中";
    case "completed":
      return "已完成";
    case "paused":
      return "已暂停";
    case "waiting_user":
      return "等待处理";
    case "awaiting_completion":
      return "等待确认";
    case "cancelled":
      return "已取消";
    default:
      return "待开始";
  }
}

export function SessionInfoPanel(props: SessionInfoPanelProps) {
  const tab = signal<PanelTab>("summary");
  const fileMode = signal<FileMode>("changed");
  const artifacts = signal<Artifact[]>([]);
  const artifactsLoading = signal(false);
  const artifactError = signal<string | null>(null);
  const listing = signal<FsListing | null>(null);
  const workspacePath = signal("");
  const filesLoading = signal(false);
  const filesError = signal<string | null>(null);
  const previewPath = signal<string | null>(null);
  const previewContent = signal("");
  const previewError = signal<string | null>(null);
  const previewLoading = signal(false);
  let loadedSession = "";

  const changedFiles = (): ReturnType<typeof changedFilesFromMessages> =>
    changedFilesFromMessages(props.messages());
  const sessionPlans = (): Plan[] =>
    props.plans().filter((plan) => plan.session_id === props.sessionId());
  const sessionGoals = (): Goal[] =>
    props.goals().filter((goal) => goal.session_id === props.sessionId());

  const loadArtifacts = async (sessionId: string): Promise<void> => {
    artifactsLoading.set(true);
    artifactError.set(null);
    try {
      const rows = await listArtifacts(sessionId);
      if (props.sessionId() === sessionId) artifacts.set(rows);
    } catch (error) {
      if (props.sessionId() === sessionId) {
        artifacts.set([]);
        artifactError.set(describeError(error));
      }
    } finally {
      if (props.sessionId() === sessionId) artifactsLoading.set(false);
    }
  };

  const loadWorkspace = async (path = ""): Promise<void> => {
    filesLoading.set(true);
    filesError.set(null);
    previewPath.set(null);
    previewContent.set("");
    previewError.set(null);
    try {
      const result = await listLocalWorkspaceFiles(path);
      listing.set(result);
      workspacePath.set(path);
    } catch (error) {
      listing.set(null);
      filesError.set(describeError(error));
    } finally {
      filesLoading.set(false);
    }
  };

  const openFile = async (path: string): Promise<void> => {
    previewPath.set(path);
    previewContent.set("");
    previewError.set(null);
    previewLoading.set(true);
    try {
      const file = await readLocalWorkspaceFile(path);
      if (previewPath() === path) previewContent.set(file.content);
    } catch (error) {
      if (previewPath() === path) previewError.set(describeError(error));
    } finally {
      if (previewPath() === path) previewLoading.set(false);
    }
  };

  const parentPath = (): string => {
    const parts = workspacePath().split("/").filter(Boolean);
    parts.pop();
    return parts.join("/");
  };

  effect(() => {
    const sessionId = props.sessionId();
    if (!props.open()) {
      loadedSession = "";
      return;
    }
    if (!sessionId || sessionId === loadedSession) return;
    loadedSession = sessionId;
    setTimeout(() => {
      if (props.sessionId() !== sessionId || !props.open()) return;
      artifacts.set([]);
      listing.set(null);
      workspacePath.set("");
      previewPath.set(null);
      void loadArtifacts(sessionId);
    }, 0);
  });

  const chooseTab = (next: PanelTab): void => {
    tab.set(next);
    if (next === "files" && fileMode() === "all" && !listing() && !filesLoading()) {
      void loadWorkspace("");
    }
  };

  const chooseFileMode = (next: FileMode): void => {
    fileMode.set(next);
    if (next === "all" && !listing() && !filesLoading()) void loadWorkspace("");
  };

  const sectionTitle = (title: string, count?: number) => (
    <View class="flex-row items-center justify-between">
      <Text class="text-xs font-semibold text-foreground">{title}</Text>
      <If when={count !== undefined}>
        <Text class="text-[11px] text-muted-foreground">{count ?? 0}</Text>
      </If>
    </View>
  );

  return (
    <View
      testID="session-info-panel"
      class={
        props.narrow()
          ? "absolute bottom-0 right-0 top-14 z-40 w-full border-l border-border bg-background"
          : "absolute bottom-0 right-0 top-14 z-30 w-[320px] border-l border-border bg-background"
      }
    >
      <View class="h-12 flex-row items-center gap-2 border-b border-border px-3">
        <View class="min-w-0 flex-1">
          <Text class="text-sm font-semibold text-foreground">会话信息</Text>
          <Text class="text-[11px] text-muted-foreground" style={{ numberOfLines: 1 }}>
            {props.sessionTitle() || "当前会话"}
          </Text>
        </View>
        <Button
          testID="session-info-close"
          accessibilityLabel="关闭会话信息"
          onPress={props.onClose}
          class="h-8 w-8 items-center justify-center rounded-[6px] active:bg-muted"
        >
          <UiIcon name="x" size={16} color={token("muted-foreground")} />
        </Button>
      </View>

      <View class="flex-row items-center gap-1 border-b border-border p-2">
        <Button
          testID="session-info-tab-summary"
          onPress={() => chooseTab("summary")}
          class={
            tab() === "summary"
              ? "flex-1 items-center rounded-[6px] bg-primary/10 px-2 py-1.5"
              : "flex-1 items-center rounded-[6px] px-2 py-1.5 active:bg-muted"
          }
        >
          <Text class="text-xs font-medium text-foreground">摘要</Text>
        </Button>
        <Button
          testID="session-info-tab-files"
          onPress={() => chooseTab("files")}
          class={
            tab() === "files"
              ? "flex-1 items-center rounded-[6px] bg-primary/10 px-2 py-1.5"
              : "flex-1 items-center rounded-[6px] px-2 py-1.5 active:bg-muted"
          }
        >
          <Text class="text-xs font-medium text-foreground">文件</Text>
        </Button>
      </View>

      <Scroll class="min-h-0 flex-1" contentStyle={{ padding: 12, gap: 16 }}>
        <If when={tab() === "summary"}>
          <View testID="session-summary" class="gap-4">
            <View class="gap-2">
              {sectionTitle("计划", sessionPlans().length)}
              <If when={sessionPlans().length === 0}>
                <Text class="text-xs text-muted-foreground">当前会话还没有计划</Text>
              </If>
              <Each of={sessionPlans().slice(0, 3)} key={(plan) => plan.id}>
                {(plan) => (
                  <Button
                    testID={`session-summary-plan-${plan().id}`}
                    onPress={props.onOpenPlanGoal}
                    class="flex-row items-center gap-2 rounded-[6px] px-2 py-2 active:bg-muted"
                  >
                    <UiIcon name="panel-top" size={15} color={token("primary")} />
                    <View class="min-w-0 flex-1">
                      <Text class="text-xs font-medium text-foreground" style={{ numberOfLines: 1 }}>
                        {plan().title}
                      </Text>
                      <Text class="text-[11px] text-muted-foreground">
                        {planStatus(plan())} · {plan().steps.length} 个步骤
                      </Text>
                    </View>
                  </Button>
                )}
              </Each>
              <If when={sessionGoals().length > 0}>
                <Button
                  testID="session-summary-goal"
                  onPress={props.onOpenPlanGoal}
                  class="flex-row items-center gap-2 rounded-[6px] bg-muted/60 px-2 py-2 active:bg-muted"
                >
                  <UiIcon name="activity" size={15} color={token("primary")} />
                  <View class="min-w-0 flex-1">
                    <Text class="text-xs font-medium text-foreground" style={{ numberOfLines: 1 }}>
                      {sessionGoals()[0].title}
                    </Text>
                    <Text class="text-[11px] text-muted-foreground">
                      {goalStatus(sessionGoals()[0])} ·{" "}
                      {sessionGoals()[0].steps.filter((step) => step.status === "completed").length}
                      /{sessionGoals()[0].steps.length} 步
                    </Text>
                  </View>
                </Button>
              </If>
            </View>

            <View class="gap-2 border-t border-border pt-4">
              {sectionTitle("更改", changedFiles().length)}
              <If when={changedFiles().length === 0}>
                <Text class="text-xs text-muted-foreground">暂无文件更改</Text>
              </If>
              <Each of={changedFiles().slice(0, 6)} key={(file) => file.path}>
                {(file) => (
                  <View class="flex-row items-center gap-2 py-1">
                    <UiIcon
                      name={file().failed ? "x" : "file-text"}
                      size={14}
                      color={token(file().failed ? "destructive" : "muted-foreground")}
                    />
                    <View class="min-w-0 flex-1">
                      <Text class="text-xs text-foreground" style={{ numberOfLines: 1 }}>
                        {file().path}
                      </Text>
                      <Text class="text-[11px] text-muted-foreground">
                        {file().source} · {file().failed ? "失败" : file().action}
                      </Text>
                    </View>
                  </View>
                )}
              </Each>
              <If when={changedFiles().length > 6}>
                <Button
                  onPress={() => chooseTab("files")}
                  class="self-start px-1 py-1 active:bg-muted"
                >
                  <Text class="text-[11px] text-primary">查看全部 {changedFiles().length} 项更改</Text>
                </Button>
              </If>
            </View>

            <View class="gap-2 border-t border-border pt-4">
              {sectionTitle("产物", artifacts().length)}
              <If when={artifactsLoading()}>
                <Text class="text-xs text-muted-foreground">正在加载产物…</Text>
              </If>
              <If when={artifactError()}>
                {(error) => <Text class="text-xs text-destructive">{error()}</Text>}
              </If>
              <If when={!artifactsLoading() && !artifactError() && artifacts().length === 0}>
                <Text class="text-xs text-muted-foreground">当前会话还没有产物</Text>
              </If>
              <Each of={artifacts()} key={(artifact) => artifact.id}>
                {(artifact) => (
                  <Button
                    testID={`session-summary-artifact-${artifact().id}`}
                    onPress={() => props.onOpenArtifact(artifact())}
                    class="flex-row items-center gap-2 rounded-[6px] px-2 py-2 active:bg-muted"
                  >
                    <UiIcon name="library" size={15} color={token("primary")} />
                    <View class="min-w-0 flex-1">
                      <Text class="text-xs font-medium text-foreground" style={{ numberOfLines: 1 }}>
                        {artifact().title}
                      </Text>
                      <Text class="text-[11px] text-muted-foreground">
                        {artifact().kind} · v{artifact().version}
                      </Text>
                    </View>
                  </Button>
                )}
              </Each>
            </View>
          </View>
        </If>

        <If when={tab() === "files"}>
          <View testID="session-files" class="gap-3">
            <View class="flex-row items-center gap-1 rounded-[6px] bg-muted p-1">
              <Button
                testID="session-files-mode-changed"
                onPress={() => chooseFileMode("changed")}
                class={
                  fileMode() === "changed"
                    ? "flex-1 items-center rounded-[5px] bg-background px-2 py-1.5"
                    : "flex-1 items-center rounded-[5px] px-2 py-1.5"
                }
              >
                <Text class="text-xs text-foreground">
                  更改文件 · {changedFiles().length}
                </Text>
              </Button>
              <Button
                testID="session-files-mode-all"
                onPress={() => chooseFileMode("all")}
                class={
                  fileMode() === "all"
                    ? "flex-1 items-center rounded-[5px] bg-background px-2 py-1.5"
                    : "flex-1 items-center rounded-[5px] px-2 py-1.5"
                }
              >
                <Text class="text-xs text-foreground">全部文件</Text>
              </Button>
            </View>

            <If when={fileMode() === "changed"}>
              <If when={changedFiles().length === 0}>
                <Text class="text-xs text-muted-foreground">当前会话还没有文件更改记录</Text>
              </If>
              <Each of={changedFiles()} key={(file) => file.path}>
                {(file) => (
                  <View testID={`changed-file-${file().path}`} class="flex-row items-center gap-2 border-b border-border py-2">
                    <UiIcon
                      name={file().failed ? "x" : "file-text"}
                      size={15}
                      color={token(file().failed ? "destructive" : "muted-foreground")}
                    />
                    <View class="min-w-0 flex-1">
                      <Text class="text-xs text-foreground" style={{ numberOfLines: 2 }}>
                        {file().path}
                      </Text>
                      <Text class="text-[11px] text-muted-foreground">
                        {file().source} · {file().failed ? "失败" : file().action}
                      </Text>
                    </View>
                  </View>
                )}
              </Each>
            </If>

            <If when={fileMode() === "all"}>
              <View class="flex-row items-center gap-2">
                <Button
                  testID="workspace-files-up"
                  disabled={!workspacePath() || filesLoading()}
                  onPress={() => {
                    void loadWorkspace(parentPath());
                  }}
                  class="h-8 w-8 items-center justify-center rounded-[6px] border border-border active:bg-muted disabled:opacity-40"
                >
                  <UiIcon name="arrow-up" size={14} color={token("foreground")} />
                </Button>
                <Text class="min-w-0 flex-1 text-xs text-muted-foreground" style={{ numberOfLines: 1 }}>
                  /{workspacePath()}
                </Text>
                <Button
                  testID="workspace-files-refresh"
                  disabled={filesLoading()}
                  onPress={() => {
                    void loadWorkspace(workspacePath());
                  }}
                  class="rounded-[6px] border border-border px-2 py-1.5 active:bg-muted disabled:opacity-40"
                >
                  <Text class="text-[11px] text-foreground">刷新</Text>
                </Button>
              </View>
              <If when={filesLoading()}>
                <Text class="text-xs text-muted-foreground">正在读取本机工作区…</Text>
              </If>
              <If when={filesError()}>
                {(error) => (
                  <View class="gap-1 rounded-[6px] bg-muted/60 p-2">
                    <Text class="text-xs text-destructive">{error()}</Text>
                    <Text class="text-[11px] text-muted-foreground">
                      请打开桌面端并授权工作目录后重试。
                    </Text>
                  </View>
                )}
              </If>
              <Each of={listing()?.entries ?? []} key={(entry) => entry.name}>
                {(entry) => (
                  <Button
                    testID={`workspace-file-${entry().name}`}
                    onPress={() => {
                      const next = workspacePath()
                        ? `${workspacePath()}/${entry().name}`
                        : entry().name;
                      if (entry().kind === "directory") void loadWorkspace(next);
                      else if (entry().kind === "file") void openFile(next);
                    }}
                    class="flex-row items-center gap-2 border-b border-border py-2 active:bg-muted"
                  >
                    <UiIcon
                      name={entry().kind === "directory" ? "folder" : "file-text"}
                      size={15}
                      color={token("muted-foreground")}
                    />
                    <Text class="min-w-0 flex-1 text-xs text-foreground" style={{ numberOfLines: 1 }}>
                      {entry().name}
                    </Text>
                    <If when={entry().kind === "file"}>
                      <Text class="text-[11px] text-muted-foreground">{entry().size} B</Text>
                    </If>
                  </Button>
                )}
              </Each>
              <If when={Boolean(listing() && listing()?.entries.length === 0)}>
                <Text class="text-xs text-muted-foreground">此目录为空</Text>
              </If>
              <If when={previewPath()}>
                <View testID="workspace-file-preview" class="gap-2 rounded-[6px] border border-border bg-muted/30 p-2">
                  <View class="flex-row items-center justify-between gap-2">
                    <Text class="min-w-0 flex-1 text-xs font-medium text-foreground" style={{ numberOfLines: 1 }}>
                      {previewPath()}
                    </Text>
                    <Button
                      onPress={() => previewPath.set(null)}
                      class="h-7 w-7 items-center justify-center rounded-[5px] active:bg-muted"
                    >
                      <UiIcon name="x" size={13} color={token("muted-foreground")} />
                    </Button>
                  </View>
                  <If when={previewLoading()}>
                    <Text class="text-xs text-muted-foreground">正在读取文件…</Text>
                  </If>
                  <If when={previewError()}>
                    {(error) => <Text class="text-xs text-destructive">{error()}</Text>}
                  </If>
                  <If when={!previewLoading() && !previewError()}>
                    <Text class="text-[11px] text-foreground" style={{ fontFamily: "monospace" }}>
                      {previewContent().slice(0, 20_000)}
                    </Text>
                  </If>
                </View>
              </If>
            </If>
          </View>
        </If>
      </Scroll>
    </View>
  );
}

