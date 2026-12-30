import { cleanup, Scroll, signal, Text, token, View } from "nsh";
import { Button, Dialog, Input } from "nsh/base";

import { searchWorkspace } from "../api";
import type {
  Artifact,
  Project,
  Session,
  UserFile,
  WorkspaceSearch,
} from "../api";
import { describeError } from "../format";

export interface GlobalSearchPanelProps {
  initialQuery?: string;
  onOpenSession: (session: Session) => void;
  onOpenProject: (project: Project) => void;
  onOpenArtifact: (artifact: Artifact) => void;
  onOpenFiles: () => void;
  onOpenKnowledge: () => void;
  onClose: () => void;
}

function snippet(raw: string, max = 96): string {
  const compact = raw.replace(/\s+/g, " ").trim();
  if (compact.length <= max) return compact;
  return `${compact.slice(0, max - 1)}…`;
}

function formatTime(raw?: string | null): string {
  if (!raw) return "";
  const parsed = new Date(raw);
  return Number.isNaN(parsed.getTime()) ? raw : parsed.toLocaleString();
}

function artifactKindLabel(kind: Artifact["kind"]): string {
  if (kind === "code") return "代码";
  if (kind === "presentation") return "演示文稿";
  return "文档";
}

function fileKindLabel(kind: UserFile["kind"]): string {
  switch (kind) {
    case "image":
      return "图片";
    case "document":
      return "文档";
    case "audio":
      return "音频";
    case "video":
      return "视频";
    default:
      return "文本";
  }
}

export function GlobalSearchPanel(props: GlobalSearchPanelProps) {
  const query = signal(props.initialQuery ?? "");
  const results = signal<WorkspaceSearch | null>(null);
  const loading = signal(false);
  const error = signal<string | null>(null);
  let timer: number | null = null;
  let requestSeq = 0;

  const runSearch = async (value: string): Promise<void> => {
    const trimmed = value.trim();
    if (!trimmed) {
      requestSeq += 1;
      results.set(null);
      loading.set(false);
      error.set(null);
      return;
    }
    const seq = ++requestSeq;
    loading.set(true);
    error.set(null);
    results.set(null);
    try {
      const data = await searchWorkspace(trimmed, 8);
      if (seq === requestSeq) results.set(data);
    } catch (cause) {
      if (seq === requestSeq) error.set(describeError(cause));
    } finally {
      if (seq === requestSeq) loading.set(false);
    }
  };

  const changeQuery = (value: string): void => {
    query.set(value);
    if (timer !== null) {
      clearTimeout(timer);
      timer = null;
    }
    if (!value.trim()) {
      requestSeq += 1;
      results.set(null);
      loading.set(false);
      error.set(null);
      return;
    }
    timer = setTimeout(() => {
      timer = null;
      void runSearch(value);
    }, 220);
  };

  const totalResults = (): number => {
    const data = results();
    if (!data) return 0;
    return (
      data.sessions.length +
      data.projects.length +
      data.artifacts.length +
      data.files.length +
      data.documents.length +
      data.knowledge.length
    );
  };

  void runSearch(query());
  cleanup(() => {
    if (timer !== null) clearTimeout(timer);
    requestSeq += 1;
  });

  return (
    <Dialog closeOnBackdropPress={true}
      testID="global-search-dialog"
      open={true}
      onOpenChange={({ open }) => {
        if (!open) props.onClose();
      }}
      animation="fade"
      backdropClass="bg-black/30"
      accessibilityLabel="全局搜索"
      class="m-auto w-[680px] gap-3 rounded-(--radius) bg-background p-4"
      style={{ maxWidth: "96%" }}
    >
      <View class="flex-row items-center justify-between gap-3">
        <View class="gap-0.5">
          <Text class="text-base font-semibold text-foreground">搜索</Text>
          <Text class="text-xs text-muted-foreground">
            会话、项目、页面、文件与知识库
          </Text>
        </View>
        <Button
          testID="global-search-close"
          onPress={props.onClose}
          class="rounded-(--radius) border border-border px-2 py-1 active:bg-muted"
        >
          <Text class="text-xs text-foreground">关闭</Text>
        </Button>
      </View>

      <Input
        testID="global-search-input"
        value={query()}
        onChange={({ value }) => changeQuery(value)}
        placeholder="搜索会话、项目、页面、文件和知识库"
        autoCapitalize="none"
        autoCorrect={false}
        returnKeyType="search"
        style={{
          paddingHorizontal: 10,
          paddingVertical: 8,
          borderWidth: 1,
          borderColor: token("input"),
          borderRadius: 8,
        }}
      />

      <If when={query().trim().length === 0}>
        <View class="rounded-(--radius) border border-dashed border-border p-4">
          <Text testID="global-search-hint" class="text-sm text-muted-foreground">
            输入关键词搜索当前空间中的会话、项目、页面、文件与知识库。
          </Text>
        </View>
      </If>

      <If when={loading()}>
        <Text testID="global-search-loading" class="text-xs text-muted-foreground">
          搜索中…
        </Text>
      </If>

      <If when={error()}>
        {(message) => (
          <Text testID="global-search-error" class="text-xs text-destructive">
            {message()}
          </Text>
        )}
      </If>

      <If when={Boolean(results()) && !loading() && totalResults() === 0}>
        <View class="rounded-(--radius) border border-dashed border-border p-4">
          <Text testID="global-search-empty" class="text-sm text-muted-foreground">
            没有找到匹配结果
          </Text>
        </View>
      </If>

      <Scroll style={{ maxHeight: 520 }} contentStyle={{ gap: 14 }}>
        <If when={results()}>
          {(data) => (
            <View class="gap-4">
              <If when={data().sessions.length > 0}>
                <View class="gap-2">
                  <Text class="text-sm font-semibold text-foreground">
                    会话（{data().sessions.length}）
                  </Text>
                  <Each of={data().sessions} key={(session) => session.id}>
                    {(session) => (
                      <View
                        testID={`search-session-row-${session().id}`}
                        class="flex-row items-center justify-between gap-3 rounded-(--radius) border border-border p-3"
                      >
                        <View class="flex-1 gap-0.5">
                          <Text class="text-sm font-medium text-foreground">
                            {session().title || "未命名会话"}
                          </Text>
                          <Text class="text-[11px] text-muted-foreground">
                            {formatTime(session().updated_at)}
                          </Text>
                        </View>
                        <Button
                          testID={`search-session-${session().id}`}
                          onPress={() => props.onOpenSession(session())}
                          class="rounded-(--radius) bg-primary/10 px-2 py-1 active:bg-primary/20"
                        >
                          <Text class="text-xs text-primary">打开</Text>
                        </Button>
                      </View>
                    )}
                  </Each>
                </View>
              </If>

              <If when={data().projects.length > 0}>
                <View class="gap-2">
                  <Text class="text-sm font-semibold text-foreground">
                    项目（{data().projects.length}）
                  </Text>
                  <Each of={data().projects} key={(project) => project.id}>
                    {(project) => (
                      <View
                        testID={`search-project-row-${project().id}`}
                        class="flex-row items-center justify-between gap-3 rounded-(--radius) border border-border p-3"
                      >
                        <View class="flex-1 gap-0.5">
                          <Text class="text-sm font-medium text-foreground">
                            {project().name}
                          </Text>
                          <Text class="text-xs text-muted-foreground">
                            {snippet(project().instructions || "项目")}
                          </Text>
                        </View>
                        <Button
                          testID={`search-project-${project().id}`}
                          onPress={() => props.onOpenProject(project())}
                          class="rounded-(--radius) bg-primary/10 px-2 py-1 active:bg-primary/20"
                        >
                          <Text class="text-xs text-primary">打开</Text>
                        </Button>
                      </View>
                    )}
                  </Each>
                </View>
              </If>

              <If when={data().artifacts.length > 0}>
                <View class="gap-2">
                  <Text class="text-sm font-semibold text-foreground">
                    页面（{data().artifacts.length}）
                  </Text>
                  <Each of={data().artifacts} key={(artifact) => artifact.id}>
                    {(artifact) => (
                      <View
                        testID={`search-artifact-row-${artifact().id}`}
                        class="flex-row items-center justify-between gap-3 rounded-(--radius) border border-border p-3"
                      >
                        <View class="flex-1 gap-0.5">
                          <Text class="text-sm font-medium text-foreground">
                            {artifact().title}
                          </Text>
                          <Text class="text-xs text-muted-foreground">
                            {artifactKindLabel(artifact().kind)}
                            {artifact().language ? ` · ${artifact().language}` : ""} ·{" "}
                            {snippet(artifact().content)}
                          </Text>
                        </View>
                        <Button
                          testID={`search-artifact-${artifact().id}`}
                          onPress={() => props.onOpenArtifact(artifact())}
                          class="rounded-(--radius) bg-primary/10 px-2 py-1 active:bg-primary/20"
                        >
                          <Text class="text-xs text-primary">打开</Text>
                        </Button>
                      </View>
                    )}
                  </Each>
                </View>
              </If>

              <If when={data().files.length > 0 || data().documents.length > 0}>
                <View class="gap-2">
                  <View class="flex-row items-center justify-between">
                    <Text class="text-sm font-semibold text-foreground">
                      文件（{data().files.length + data().documents.length}）
                    </Text>
                    <Button
                      testID="search-open-files"
                      onPress={props.onOpenFiles}
                      class="rounded-(--radius) border border-border px-2 py-1 active:bg-muted"
                    >
                      <Text class="text-xs text-foreground">打开文件库</Text>
                    </Button>
                  </View>
                  <Each of={data().files} key={(file) => file.id}>
                    {(file) => (
                      <View
                        testID={`search-file-row-${file().id}`}
                        class="flex-row items-center justify-between gap-3 rounded-(--radius) border border-border p-3"
                      >
                        <View class="flex-1 gap-0.5">
                          <Text class="text-sm font-medium text-foreground">
                            {file().name}
                          </Text>
                          <Text class="text-xs text-muted-foreground">
                            {fileKindLabel(file().kind)} · {file().mime} ·{" "}
                            {Math.max(1, Math.round(file().byte_size / 1024))} KB
                          </Text>
                        </View>
                        <Button
                          testID={`search-file-${file().id}`}
                          onPress={props.onOpenFiles}
                          class="rounded-(--radius) bg-primary/10 px-2 py-1 active:bg-primary/20"
                        >
                          <Text class="text-xs text-primary">查看</Text>
                        </Button>
                      </View>
                    )}
                  </Each>
                  <Each of={data().documents} key={(document) => document.id}>
                    {(document) => (
                      <View
                        testID={`search-document-row-${document().id}`}
                        class="flex-row items-center justify-between gap-3 rounded-(--radius) border border-border p-3"
                      >
                        <View class="flex-1 gap-0.5">
                          <Text class="text-sm font-medium text-foreground">
                            {document().name}
                          </Text>
                          <Text class="text-xs text-muted-foreground">
                            知识库文件 · {document().mime} · {document().status}
                          </Text>
                        </View>
                        <Button
                          testID={`search-document-${document().id}`}
                          onPress={props.onOpenKnowledge}
                          class="rounded-(--radius) bg-primary/10 px-2 py-1 active:bg-primary/20"
                        >
                          <Text class="text-xs text-primary">查看</Text>
                        </Button>
                      </View>
                    )}
                  </Each>
                </View>
              </If>

              <If when={data().knowledge.length > 0}>
                <View class="gap-2">
                  <View class="flex-row items-center justify-between">
                    <Text class="text-sm font-semibold text-foreground">
                      知识库片段（{data().knowledge.length}）
                    </Text>
                    <Button
                      testID="search-open-knowledge"
                      onPress={props.onOpenKnowledge}
                      class="rounded-(--radius) border border-border px-2 py-1 active:bg-muted"
                    >
                      <Text class="text-xs text-foreground">打开知识库</Text>
                    </Button>
                  </View>
                  <Each of={data().knowledge} key={(hit) => hit.chunk_id}>
                    {(hit) => (
                      <View
                        testID={`search-knowledge-row-${hit().chunk_id}`}
                        class="flex-row items-center justify-between gap-3 rounded-(--radius) border border-border p-3"
                      >
                        <View class="flex-1 gap-0.5">
                          <Text class="text-sm font-medium text-foreground">
                            {hit().document_name}
                            {hit().page ? ` · 第 ${hit().page} 页` : ""}
                          </Text>
                          <Text class="text-xs text-muted-foreground">
                            {snippet(hit().content)}
                          </Text>
                        </View>
                        <Button
                          testID={`search-knowledge-${hit().chunk_id}`}
                          onPress={props.onOpenKnowledge}
                          class="rounded-(--radius) bg-primary/10 px-2 py-1 active:bg-primary/20"
                        >
                          <Text class="text-xs text-primary">查看</Text>
                        </Button>
                      </View>
                    )}
                  </Each>
                </View>
              </If>
            </View>
          )}
        </If>
      </Scroll>
    </Dialog>
  );
}
