import { openUrl, Scroll, signal, Text, View } from "nsh";
import type { Accessor } from "nsh";
import { Button, Dialog } from "nsh/base";

import { getArtifact, listSites, listSpaceArtifacts } from "../api";
import type { Artifact, Site } from "../api";
import { apiBaseUrl } from "../config";
import { describeError } from "../format";
import { FileLibraryPanel } from "./FileLibraryPanel";
import { MediaPanel } from "./MediaPanel";

export type SpaceTab = "pages" | "media" | "files" | "sites";

export interface SpacePanelProps {
  initialTab?: SpaceTab;
  canCreatePage: Accessor<boolean>;
  onCreatePage: () => void;
  onOpenArtifact: (artifact: Artifact) => void;
  onClose: () => void;
}

function kindLabel(kind: Artifact["kind"]): string {
  if (kind === "code") return "代码";
  if (kind === "presentation") return "演示文稿";
  return "文档";
}

function formatDate(raw?: string): string {
  if (!raw) return "";
  const parsed = new Date(raw);
  return Number.isNaN(parsed.getTime()) ? raw : parsed.toLocaleString();
}

export function SpacePanel(props: SpacePanelProps) {
  const tab = signal<SpaceTab>(props.initialTab ?? "pages");
  const artifacts = signal<Artifact[]>([]);
  const sites = signal<Site[]>([]);
  const loading = signal(false);
  const sitesLoading = signal(false);
  const message = signal<string | null>(null);
  const sitesMessage = signal<string | null>(null);

  const loadArtifacts = async (): Promise<void> => {
    loading.set(true);
    message.set(null);
    try {
      artifacts.set(await listSpaceArtifacts(100));
    } catch (error) {
      message.set(describeError(error));
    } finally {
      loading.set(false);
    }
  };

  const loadSites = async (): Promise<void> => {
    sitesLoading.set(true);
    sitesMessage.set(null);
    try {
      sites.set(await listSites());
    } catch (error) {
      sitesMessage.set(describeError(error));
    } finally {
      sitesLoading.set(false);
    }
  };

  const editSite = async (site: Site): Promise<void> => {
    try {
      const artifact = await getArtifact(site.artifact_id);
      props.onOpenArtifact(artifact);
    } catch (error) {
      sitesMessage.set(describeError(error));
    }
  };

  void loadArtifacts();

  return (
    <Dialog closeOnBackdropPress={true}
      testID="space-dialog"
      open={true}
      onOpenChange={({ open }) => {
        if (!open) props.onClose();
      }}
      animation="fade"
      backdropClass="bg-black/30"
      accessibilityLabel="空间内容中心"
      class="m-auto w-[900px] gap-2 rounded-(--radius) bg-background p-4"
      style={{ maxWidth: "96%" }}
    >
      <View class="flex-row items-center justify-between border-b border-border pb-2">
        <View class="gap-0.5">
          <Text class="text-base font-semibold text-foreground">空间内容中心</Text>
          <Text class="text-xs text-muted-foreground">页面、媒体、文件与网站</Text>
        </View>
        <Button
          testID="space-close"
          onPress={props.onClose}
          class="rounded-(--radius) border border-border px-2 py-1 active:bg-muted"
        >
          <Text class="text-xs text-foreground">关闭</Text>
        </Button>
      </View>

      <View class="flex-row flex-wrap items-center gap-1 border-b border-border pb-2">
        <Button
          testID="space-tab-pages"
          onPress={() => tab.set("pages")}
          class={
            tab() === "pages"
              ? "rounded-(--radius) bg-primary px-3 py-1.5 active:bg-primary/90"
              : "rounded-(--radius) border border-border px-3 py-1.5 active:bg-muted"
          }
        >
          <Text
            class={
              tab() === "pages"
                ? "text-xs text-primary-foreground"
                : "text-xs text-foreground"
            }
          >
            页面
          </Text>
        </Button>
        <Button
          testID="space-tab-media"
          onPress={() => tab.set("media")}
          class={
            tab() === "media"
              ? "rounded-(--radius) bg-primary px-3 py-1.5 active:bg-primary/90"
              : "rounded-(--radius) border border-border px-3 py-1.5 active:bg-muted"
          }
        >
          <Text
            class={
              tab() === "media"
                ? "text-xs text-primary-foreground"
                : "text-xs text-foreground"
            }
          >
            媒体
          </Text>
        </Button>
        <Button
          testID="space-tab-files"
          onPress={() => tab.set("files")}
          class={
            tab() === "files"
              ? "rounded-(--radius) bg-primary px-3 py-1.5 active:bg-primary/90"
              : "rounded-(--radius) border border-border px-3 py-1.5 active:bg-muted"
          }
        >
          <Text
            class={
              tab() === "files"
                ? "text-xs text-primary-foreground"
                : "text-xs text-foreground"
            }
          >
            文件
          </Text>
        </Button>
        <Button
          testID="space-tab-sites"
          onPress={() => {
            tab.set("sites");
            void loadSites();
          }}
          class={
            tab() === "sites"
              ? "rounded-(--radius) bg-primary px-3 py-1.5 active:bg-primary/90"
              : "rounded-(--radius) border border-border px-3 py-1.5 active:bg-muted"
          }
        >
          <Text
            class={
              tab() === "sites"
                ? "text-xs text-primary-foreground"
                : "text-xs text-foreground"
            }
          >
            网站
          </Text>
        </Button>
      </View>

      <If when={tab() === "pages"}>
        <View class="gap-2" style={{ height: 500 }}>
          <View class="flex-row items-center justify-between gap-2">
            <Text class="text-sm font-medium text-foreground">
              页面（{artifacts().length}）
            </Text>
            <View class="flex-row items-center gap-1">
              <Button
                testID="space-new-page"
                disabled={!props.canCreatePage()}
                onPress={props.onCreatePage}
                class="rounded-(--radius) bg-primary px-2 py-1 active:bg-primary/90 disabled:opacity-50"
              >
                <Text class="text-xs text-primary-foreground">新建页面</Text>
              </Button>
              <Button
                testID="space-pages-refresh"
                disabled={loading()}
                onPress={() => {
                  void loadArtifacts();
                }}
                class="rounded-(--radius) border border-border px-2 py-1 active:bg-muted disabled:opacity-50"
              >
                <Text class="text-xs text-foreground">
                  {loading() ? "加载中…" : "刷新"}
                </Text>
              </Button>
            </View>
          </View>
          <If when={message()}>
            {(text) => (
              <Text testID="space-message" class="text-xs text-destructive">
                {text()}
              </Text>
            )}
          </If>
          <If when={!loading() && artifacts().length === 0}>
            <Text testID="space-pages-empty" class="text-sm text-muted-foreground">
              还没有页面。从对话中保存画布，或新建页面开始编辑。
            </Text>
          </If>
          <Scroll style={{ flex: 1 }} contentStyle={{ gap: 8 }}>
            <Each of={artifacts()} key={(artifact) => artifact.id}>
              {(artifact) => (
                <View
                  testID={`space-page-${artifact().id}`}
                  class="flex-row items-center gap-2 rounded-(--radius) border border-border bg-background p-2"
                >
                  <View class="flex-1">
                    <Text class="text-sm text-foreground" style={{ numberOfLines: 1 }}>
                      {artifact().title}
                    </Text>
                    <Text class="text-xs text-muted-foreground">
                      {kindLabel(artifact().kind)} · {artifact().language || "text"} · v
                      {artifact().version}
                      {artifact().updated_at
                        ? ` · ${formatDate(artifact().updated_at)}`
                        : ""}
                    </Text>
                  </View>
                  <Button
                    testID={`space-open-page-${artifact().id}`}
                    onPress={() => props.onOpenArtifact(artifact())}
                    class="rounded-(--radius) border border-border px-2 py-1 active:bg-muted"
                  >
                    <Text class="text-xs text-primary">打开</Text>
                  </Button>
                </View>
              )}
            </Each>
          </Scroll>
        </View>
      </If>

      <If when={tab() === "media"}>
        <View style={{ height: 500 }}>
          <MediaPanel />
        </View>
      </If>

      <If when={tab() === "files"}>
        <View style={{ height: 500 }}>
          <FileLibraryPanel />
        </View>
      </If>

      <If when={tab() === "sites"}>
        <View class="gap-2" style={{ height: 500 }}>
          <View class="flex-row items-center justify-between gap-2">
            <Text class="text-sm font-medium text-foreground">
              网站（{sites().length}）
            </Text>
            <Button
              testID="space-sites-refresh"
              disabled={sitesLoading()}
              onPress={() => {
                void loadSites();
              }}
              class="rounded-(--radius) border border-border px-2 py-1 active:bg-muted disabled:opacity-50"
            >
              <Text class="text-xs text-foreground">
                {sitesLoading() ? "加载中…" : "刷新"}
              </Text>
            </Button>
          </View>
          <If when={sitesMessage()}>
            {(text) => (
              <Text testID="space-sites-message" class="text-xs text-destructive">
                {text()}
              </Text>
            )}
          </If>
          <If when={!sitesLoading() && sites().length === 0}>
            <Text testID="space-sites-empty" class="text-sm text-muted-foreground">
              还没有已发布网站。在画布工具栏点击“网站”即可发布。
            </Text>
          </If>
          <Scroll style={{ flex: 1 }} contentStyle={{ gap: 8 }}>
            <Each of={sites()} key={(site) => site.id}>
              {(site) => (
                <View
                  testID={`space-site-${site().id}`}
                  class="flex-row items-center gap-2 rounded-(--radius) border border-border bg-background p-2"
                >
                  <View class="flex-1">
                    <Text class="text-sm text-foreground" style={{ numberOfLines: 1 }}>
                      {site().title}
                    </Text>
                    <Text class="text-xs text-muted-foreground">
                      {site().path} · 画布 v{site().artifact_version} ·{" "}
                      {formatDate(site().published_at)}
                    </Text>
                  </View>
                  <Button
                    testID={`space-site-open-${site().id}`}
                    onPress={() => {
                      void openUrl(
                        `${apiBaseUrl().replace(/\/+$/, "")}${site().path}`,
                      );
                    }}
                    class="rounded-(--radius) border border-border px-2 py-1 active:bg-muted"
                  >
                    <Text class="text-xs text-primary">打开</Text>
                  </Button>
                  <Button
                    testID={`space-site-edit-${site().id}`}
                    onPress={() => {
                      void editSite(site());
                    }}
                    class="rounded-(--radius) border border-border px-2 py-1 active:bg-muted"
                  >
                    <Text class="text-xs text-primary">编辑</Text>
                  </Button>
                </View>
              )}
            </Each>
          </Scroll>
        </View>
      </If>
    </Dialog>
  );
}
