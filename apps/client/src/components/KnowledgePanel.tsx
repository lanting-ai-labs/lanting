import { Scroll, signal, Text, token, View } from "nsh";
import { AlertDialog, Button, Input, Select } from "nsh/base";
import type { SelectItem } from "nsh/base";

import {
  createCollection,
  createDocument,
  deleteCollection,
  deleteDocument,
  listCollections,
  listDocuments,
  listProjects,
  renameCollection,
  searchKnowledge,
} from "../api";
import type { Collection, Document, DocumentStatus, Project, SearchHit } from "../api";
import { describeError, formatBytes, formatScore, truncateText } from "../format";

const ALL_COLLECTIONS = "__all__";
const ALL_PROJECTS = "__all_projects__";

const MIME_OPTIONS = ["text/markdown", "text/plain", "text/html"];

const STATUS_CLASS: Record<DocumentStatus, string> = {
  pending: "border-border bg-muted text-muted-foreground",
  indexing: "border-primary/30 bg-primary/10 text-primary",
  ready: "border-primary/30 bg-primary/10 text-primary",
  failed: "border-destructive/30 bg-destructive/10 text-destructive",
};

const fieldStyle = {
  paddingHorizontal: 10,
  paddingVertical: 8,
  borderWidth: 1,
  borderColor: token("input"),
  borderRadius: 8,
};

function hitLocation(hit: SearchHit): string {
  if (hit.page !== undefined && hit.page !== null) {
    return `第 ${hit.page} 页 · 偏移 ${hit.char_offset}`;
  }
  return `偏移 ${hit.char_offset}`;
}

function errorSummary(error?: string | null): string {
  if (!error || error.trim().length === 0) return "索引失败（未提供原因）";
  return truncateText(error, 80);
}

export interface KnowledgePanelProps {
  activeProjectId?: string | null;
}

export function KnowledgePanel(props: KnowledgePanelProps = {}) {
  const collections = signal<Collection[]>([]);
  const projects = signal<Project[]>([]);
  const projectFilter = signal<string>(props.activeProjectId ?? ALL_PROJECTS);
  const selectedCollectionId = signal<string | null>(null);
  const documents = signal<Document[]>([]);
  const newCollectionName = signal("");
  const renamingCollectionId = signal<string | null>(null);
  const renameCollectionDraft = signal("");
  const docName = signal("");
  const docMime = signal("text/markdown");
  const docContent = signal("");
  const searchQuery = signal("");
  const searchCollectionId = signal<string | null>(null);
  const topKInput = signal("10");
  const hits = signal<SearchHit[]>([]);
  const searched = signal(false);
  const message = signal<string | null>(null);
  const busy = signal(false);
  const searching = signal(false);

  const loadDocuments = async (collectionId: string | null): Promise<void> => {
    try {
      const filter = projectFilter();
      documents.set(
        await listDocuments({
          collectionId,
          projectId: filter === ALL_PROJECTS ? undefined : filter,
        }),
      );
    } catch (error) {
      message.set(describeError(error));
    }
  };

  const loadCollections = async (): Promise<void> => {
    try {
      const filter = projectFilter();
      const list = await listCollections({
        projectId: filter === ALL_PROJECTS ? undefined : filter,
      });
      collections.set(list);
      const active = selectedCollectionId();
      if (active && !list.some((collection) => collection.id === active)) {
        selectedCollectionId.set(null);
        await loadDocuments(null);
      }
    } catch (error) {
      message.set(describeError(error));
    }
  };

  const loadProjects = async (): Promise<void> => {
    try {
      const rows = await listProjects();
      projects.set(rows);
      const filter = projectFilter();
      if (filter !== ALL_PROJECTS && !rows.some((project) => project.id === filter)) {
        projectFilter.set(ALL_PROJECTS);
      }
    } catch {
      // Project filtering is optional; the panel still lists space collections.
    }
  };

  const selectProjectFilter = (value: string): void => {
    projectFilter.set(value);
    selectedCollectionId.set(null);
    searchCollectionId.set(null);
    hits.set([]);
    searched.set(false);
    void loadDocuments(null);
    void loadCollections();
  };

  const selectCollection = (collectionId: string | null): void => {
    selectedCollectionId.set(collectionId);
    message.set(null);
    void loadDocuments(collectionId);
  };

  const addCollection = async (): Promise<void> => {
    const name = newCollectionName().trim();
    if (!name) {
      message.set("请填写集合名称");
      return;
    }
    message.set(null);
    busy.set(true);
    try {
      const filter = projectFilter();
      await createCollection({
        name,
        project_id: filter === ALL_PROJECTS ? undefined : filter,
      });
      newCollectionName.set("");
      await loadCollections();
    } catch (error) {
      message.set(describeError(error));
    } finally {
      busy.set(false);
    }
  };

  const removeCollection = async (collection: Collection): Promise<void> => {
    const result = await AlertDialog.show({
      closeOnBackdropPress: true,
      title: "删除集合？",
      description: `“${collection.name}” 删除后无法恢复；集合里的文档会保留。`,
      actions: [
        { id: "cancel", label: "取消", role: "cancel" },
        { id: "delete", label: "删除", role: "destructive" },
      ],
    });
    if (result.action !== "delete") return;
    message.set(null);
    try {
      await deleteCollection(collection.id);
      if (selectedCollectionId() === collection.id) {
        selectedCollectionId.set(null);
        await loadDocuments(null);
      }
      await loadCollections();
    } catch (error) {
      message.set(describeError(error));
    }
  };

  const startRenameCollection = (collection: Collection): void => {
    renamingCollectionId.set(collection.id);
    renameCollectionDraft.set(collection.name);
  };

  const cancelRenameCollection = (): void => {
    renamingCollectionId.set(null);
    renameCollectionDraft.set("");
  };

  const commitRenameCollection = async (): Promise<void> => {
    const id = renamingCollectionId();
    const name = renameCollectionDraft().trim();
    if (!id || !name) return;
    message.set(null);
    busy.set(true);
    try {
      const updated = await renameCollection(id, name);
      collections.update((list) =>
        list.map((collection) => (collection.id === id ? updated : collection)),
      );
      cancelRenameCollection();
    } catch (error) {
      message.set(describeError(error));
    } finally {
      busy.set(false);
    }
  };

  const uploadDocument = async (): Promise<void> => {
    const name = docName().trim();
    const content = docContent();
    if (!name) {
      message.set("请填写文档名称");
      return;
    }
    if (content.trim().length === 0) {
      message.set("请粘贴文档内容");
      return;
    }
    message.set(null);
    busy.set(true);
    try {
      await createDocument({
        collection_id: selectedCollectionId() ?? undefined,
        name,
        mime: docMime(),
        content,
      });
      docName.set("");
      docContent.set("");
      await loadDocuments(selectedCollectionId());
    } catch (error) {
      message.set(describeError(error));
    } finally {
      busy.set(false);
    }
  };

  const removeDocument = async (document: Document): Promise<void> => {
    const result = await AlertDialog.show({
      closeOnBackdropPress: true,
      title: "删除文档？",
      description: `“${document.name}” 及其分块会被删除，无法恢复。`,
      actions: [
        { id: "cancel", label: "取消", role: "cancel" },
        { id: "delete", label: "删除", role: "destructive" },
      ],
    });
    if (result.action !== "delete") return;
    message.set(null);
    try {
      await deleteDocument(document.id);
      await loadDocuments(selectedCollectionId());
    } catch (error) {
      message.set(describeError(error));
    }
  };

  const runSearch = async (): Promise<void> => {
    const query = searchQuery().trim();
    if (!query) {
      message.set("请输入检索词");
      return;
    }
    const parsed = Number.parseInt(topKInput().trim(), 10);
    const topK = Number.isFinite(parsed) && parsed > 0 ? parsed : 10;
    message.set(null);
    searching.set(true);
    try {
      const result = await searchKnowledge(query, {
        collectionId: searchCollectionId(),
        projectId: projectFilter() === ALL_PROJECTS ? undefined : projectFilter(),
        topK,
      });
      hits.set(result);
      searched.set(true);
    } catch (error) {
      message.set(describeError(error));
    } finally {
      searching.set(false);
    }
  };

  const searchCollectionItems = (): SelectItem[] => [
    { value: ALL_COLLECTIONS, title: "全部集合" },
    ...collections().map((collection) => ({ value: collection.id, title: collection.name })),
  ];

  const mimeItems = (): SelectItem[] =>
    MIME_OPTIONS.map((mime) => ({ value: mime, title: mime }));

  const projectItems = (): SelectItem[] => [
    { value: ALL_PROJECTS, title: "全部项目" },
    ...projects().map((project) => ({ value: project.id, title: project.name })),
  ];

  const projectFilterTitle = (): string => {
    const filter = projectFilter();
    if (filter === ALL_PROJECTS) return "全部项目";
    return projects().find((project) => project.id === filter)?.name ?? filter;
  };

  const activeCollectionName = (): string => {
    const id = selectedCollectionId();
    if (!id) return "全部集合";
    const found = collections().find((collection) => collection.id === id);
    return found ? found.name : id;
  };

  void loadProjects();
  void loadCollections();
  void loadDocuments(null);

  return (
    <View testID="knowledge-panel" style={{ flex: 1 }}>
      <Scroll style={{ flex: 1 }} contentStyle={{ padding: 20, gap: 16 }}>
        <If when={message()}>
          {(text) => (
            <View
              testID="knowledge-error"
              class="rounded-(--radius) border border-destructive/30 bg-destructive/10 px-2 py-1.5"
            >
              <Text class="text-xs text-destructive">{text()}</Text>
            </View>
          )}
        </If>

        <View class="gap-2 rounded-(--radius) border border-border p-3">
          <View class="flex-row items-center justify-between">
            <Text class="text-sm font-medium text-foreground">集合</Text>
            <Text class="text-xs text-muted-foreground">当前：{activeCollectionName()}</Text>
          </View>
          <View class="flex-row items-center gap-2">
            <Text class="text-xs text-muted-foreground">项目范围</Text>
            <View class="flex-1">
              <Select
                testID="knowledge-project-filter"
                items={projectItems()}
                value={projectFilter()}
                onChange={({ value }) => {
                  if (typeof value === "string" && value) selectProjectFilter(value);
                }}
                accessibilityLabel="项目范围"
                popupClass="rounded-(--radius) border border-border bg-popover p-1 shadow-md"
                backdropClass="bg-black/30"
                itemClass="rounded-(--radius) px-2 py-1.5 text-sm text-popover-foreground focus:bg-accent selected:font-medium"
                trigger={
                  <View
                    testID="knowledge-project-trigger"
                    class="flex-row items-center justify-between gap-2 rounded-(--radius) border border-input bg-background px-2 py-1.5 active:bg-accent"
                  >
                    <Text class="text-sm text-foreground" style={{ numberOfLines: 1 }}>
                      {projectFilterTitle()}
                    </Text>
                    <Text class="text-xs text-muted-foreground">▾</Text>
                  </View>
                }
              />
            </View>
          </View>
          <View class="flex-row items-center gap-2">
            <Input
              testID="collection-name-input"
              value={newCollectionName()}
              onChange={({ value }) => newCollectionName.set(value)}
              placeholder="新集合名称"
              style={{ flex: 1, ...fieldStyle }}
            />
            <Button
              testID="collection-create"
              onPress={() => {
                void addCollection();
              }}
              disabled={busy()}
              class="rounded-(--radius) bg-primary px-3 py-2 active:bg-primary/90 disabled:opacity-50"
            >
              <Text class="text-sm text-primary-foreground">新建</Text>
            </Button>
          </View>

          <View class="gap-1">
            <Button
              testID="collection-select-all"
              onPress={() => selectCollection(null)}
              class={
                selectedCollectionId() === null
                  ? "rounded-(--radius) bg-primary/10 px-2 py-1.5 active:bg-primary/20"
                  : "rounded-(--radius) px-2 py-1.5 active:bg-muted"
              }
            >
              <Text class="text-sm text-foreground">全部集合</Text>
            </Button>
            <Each of={collections()} key={(collection) => collection.id}>
              {(collection) => (
                <View
                  testID={`collection-row-${collection().id}`}
                  class="flex-row items-center gap-1"
                >
                  <If
                    when={renamingCollectionId() === collection().id}
                    else={
                      <View class="flex-1 flex-row items-center gap-1">
                        <Button
                          testID={`collection-select-${collection().id}`}
                          onPress={() => selectCollection(collection().id)}
                          class={
                            selectedCollectionId() === collection().id
                              ? "flex-1 rounded-(--radius) bg-primary/10 px-2 py-1.5 active:bg-primary/20"
                              : "flex-1 rounded-(--radius) px-2 py-1.5 active:bg-muted"
                          }
                        >
                          <Text class="text-sm text-foreground" style={{ numberOfLines: 1 }}>
                            {collection().name}
                          </Text>
                        </Button>
                        <Button
                          testID={`collection-rename-${collection().id}`}
                          onPress={() => startRenameCollection(collection())}
                          class="rounded-(--radius) px-2 py-1.5 active:bg-muted"
                        >
                          <Text class="text-xs text-muted-foreground">重命名</Text>
                        </Button>
                        <Button
                          testID={`collection-delete-${collection().id}`}
                          onPress={() => {
                            void removeCollection(collection());
                          }}
                          class="rounded-(--radius) px-2 py-1.5 active:bg-muted"
                        >
                          <Text class="text-xs text-destructive">删除</Text>
                        </Button>
                      </View>
                    }
                  >
                    <Input
                      testID="collection-rename-input"
                      value={renameCollectionDraft()}
                      onChange={({ value }) => renameCollectionDraft.set(value)}
                      onSubmit={() => {
                        void commitRenameCollection();
                      }}
                      returnKeyType="done"
                      submitBehavior="submit"
                      style={{ flex: 1, ...fieldStyle }}
                    />
                    <Button
                      testID="collection-rename-save"
                      disabled={busy() || !renameCollectionDraft().trim()}
                      onPress={() => {
                        void commitRenameCollection();
                      }}
                      class="rounded-(--radius) bg-primary px-2 py-1.5 active:bg-primary/90 disabled:opacity-50"
                    >
                      <Text class="text-xs text-primary-foreground">保存</Text>
                    </Button>
                    <Button
                      testID="collection-rename-cancel"
                      onPress={cancelRenameCollection}
                      class="rounded-(--radius) border border-border px-2 py-1.5 active:bg-muted"
                    >
                      <Text class="text-xs text-foreground">取消</Text>
                    </Button>
                  </If>
                </View>
              )}
            </Each>
            <If when={collections().length === 0}>
              <Text class="text-xs text-muted-foreground">暂无集合</Text>
            </If>
          </View>
        </View>

        <View class="gap-2 rounded-(--radius) border border-border p-3">
          <Text class="text-sm font-medium text-foreground">上传文档</Text>
          <Input
            testID="document-name-input"
            value={docName()}
            onChange={({ value }) => docName.set(value)}
            placeholder="文档名称（如 handbook.md）"
            autoCapitalize="none"
            autoCorrect={false}
            style={fieldStyle}
          />
          <Select
            testID="document-mime-select"
            items={mimeItems()}
            value={docMime()}
            onChange={({ value }) => {
              if (value) docMime.set(value);
            }}
            accessibilityLabel="文档 MIME"
            popupClass="rounded-(--radius) border border-border bg-popover p-1 shadow-md"
            backdropClass="bg-black/30"
            itemClass="rounded-(--radius) px-2 py-1.5 text-sm text-popover-foreground focus:bg-accent selected:font-medium"
            trigger={
              <View
                testID="document-mime-trigger"
                class="flex-row items-center justify-between gap-2 rounded-(--radius) border border-input bg-background px-2 py-1.5 active:bg-accent"
              >
                <Text class="text-sm text-foreground">{docMime()}</Text>
                <Text class="text-xs text-muted-foreground">▾</Text>
              </View>
            }
          />
          <Input
            testID="document-content-input"
            value={docContent()}
            onChange={({ value }) => docContent.set(value)}
            placeholder="粘贴文本内容（M2 只接受纯文本）"
            multiline
            style={{ ...fieldStyle, minHeight: 96 }}
          />
          <Button
            testID="document-upload"
            onPress={() => {
              void uploadDocument();
            }}
            disabled={busy()}
            class="items-center rounded-(--radius) bg-primary px-3 py-2 active:bg-primary/90 disabled:opacity-50"
          >
            <Text class="text-sm text-primary-foreground">上传</Text>
          </Button>
        </View>

        <View class="gap-2 rounded-(--radius) border border-border p-3">
          <Text class="text-sm font-medium text-foreground">文档</Text>
          <If
            when={documents().length === 0}
            else={
              <View class="gap-2">
                <Each of={documents()} key={(document) => document.id}>
                  {(document) => (
                    <View
                      testID={`document-row-${document().id}`}
                      class="gap-1 rounded-(--radius) border border-border p-2"
                    >
                      <View class="flex-row items-center gap-2">
                        <Text
                          class="flex-1 text-sm text-foreground"
                          style={{ numberOfLines: 1 }}
                        >
                          {document().name}
                        </Text>
                        <View
                          testID={`document-status-${document().id}`}
                          class={`rounded-(--radius) border px-1.5 py-0.5 ${STATUS_CLASS[document().status]}`}
                        >
                          <Text class="text-xs">{document().status}</Text>
                        </View>
                        <Button
                          testID={`document-delete-${document().id}`}
                          onPress={() => {
                            void removeDocument(document());
                          }}
                          class="rounded-(--radius) px-2 py-1 active:bg-muted"
                        >
                          <Text class="text-xs text-destructive">删除</Text>
                        </Button>
                      </View>
                      <Text class="text-xs text-muted-foreground">
                        {document().mime} · {formatBytes(document().byte_size)}
                      </Text>
                      <If when={document().status === "failed"}>
                        <Text
                          testID={`document-error-${document().id}`}
                          class="text-xs text-destructive"
                        >
                          {errorSummary(document().error)}
                        </Text>
                      </If>
                    </View>
                  )}
                </Each>
              </View>
            }
          >
            <Text class="text-sm text-muted-foreground">暂无文档</Text>
          </If>
        </View>

        <View class="gap-2 rounded-(--radius) border border-border p-3">
          <Text class="text-sm font-medium text-foreground">检索</Text>
          <Input
            testID="kb-search-input"
            value={searchQuery()}
            onChange={({ value }) => searchQuery.set(value)}
            onSubmit={() => {
              void runSearch();
            }}
            placeholder="检索词"
            returnKeyType="search"
            submitBehavior="submit"
            style={fieldStyle}
          />
          <View class="flex-row items-center gap-2">
            <View style={{ flex: 1 }}>
              <Select
                testID="kb-collection-select"
                items={searchCollectionItems()}
                value={searchCollectionId() ?? ALL_COLLECTIONS}
                onChange={({ value }) =>
                  searchCollectionId.set(
                    value === null || value === ALL_COLLECTIONS ? null : value,
                  )
                }
                accessibilityLabel="检索集合"
                popupClass="rounded-(--radius) border border-border bg-popover p-1 shadow-md"
                backdropClass="bg-black/30"
                itemClass="rounded-(--radius) px-2 py-1.5 text-sm text-popover-foreground focus:bg-accent selected:font-medium"
                trigger={
                  <View
                    testID="kb-collection-trigger"
                    class="flex-row items-center justify-between gap-2 rounded-(--radius) border border-input bg-background px-2 py-1.5 active:bg-accent"
                  >
                    <Text class="text-sm text-foreground" style={{ numberOfLines: 1 }}>
                      {searchCollectionId() === null
                        ? "全部集合"
                        : (collections().find((item) => item.id === searchCollectionId())?.name ??
                          searchCollectionId())}
                    </Text>
                    <Text class="text-xs text-muted-foreground">▾</Text>
                  </View>
                }
              />
            </View>
            <Input
              testID="kb-top-k-input"
              value={topKInput()}
              onChange={({ value }) => topKInput.set(value)}
              placeholder="top_k"
              keyboardType="numeric"
              style={{ width: 72, ...fieldStyle }}
            />
            <Button
              testID="kb-search-button"
              onPress={() => {
                void runSearch();
              }}
              disabled={searching()}
              class="rounded-(--radius) bg-primary px-3 py-2 active:bg-primary/90 disabled:opacity-50"
            >
              <Text class="text-sm text-primary-foreground">检索</Text>
            </Button>
          </View>

          <If when={searched()}>
            <View class="gap-2">
              <Text class="text-xs text-muted-foreground">
                {hits().length === 0 ? "没有命中" : `命中 ${hits().length} 条`}
              </Text>
              <Each of={hits()} key={(hit) => hit.chunk_id}>
                {(hit) => (
                  <View
                    testID={`kb-hit-${hit().chunk_id}`}
                    class="gap-1 rounded-(--radius) border border-border p-2"
                  >
                    <View class="flex-row items-center justify-between gap-2">
                      <Text
                        class="flex-1 text-sm font-medium text-foreground"
                        style={{ numberOfLines: 1 }}
                      >
                        {hit().document_name}
                      </Text>
                      <Text
                        testID={`kb-hit-score-${hit().chunk_id}`}
                        class="text-xs text-muted-foreground"
                      >
                        {formatScore(hit().score)}
                      </Text>
                    </View>
                    <Text class="text-xs text-muted-foreground">{hitLocation(hit())}</Text>
                    <Text
                      testID={`kb-hit-content-${hit().chunk_id}`}
                      class="text-xs text-foreground"
                    >
                      {truncateText(hit().content, 200)}
                    </Text>
                  </View>
                )}
              </Each>
            </View>
          </If>
        </View>

        <Text class="text-xs text-muted-foreground">
          POST /documents 只接受 text/plain、text/markdown、text/html；400 错误（如
          unsupported_mime、empty_name、empty_content、empty_query）会在上方错误条显示。
        </Text>
      </Scroll>
    </View>
  );
}
