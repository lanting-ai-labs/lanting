import { Clipboard, openUrl, signal, Text, token, View } from "nsh";
import { Button, Dialog, Input, TextView } from "nsh/base";

import {
  getArtifactSite,
  publishArtifactSite,
  unpublishArtifactSite,
} from "../api";
import type { Artifact, Site } from "../api";
import { apiBaseUrl } from "../config";
import { describeError } from "../format";

export interface SitePanelProps {
  artifact: Artifact;
  onClose: () => void;
}

function publicSiteUrl(site: Site): string {
  return `${apiBaseUrl().replace(/\/+$/, "")}${site.path}`;
}

const fieldStyle = {
  paddingHorizontal: 10,
  paddingVertical: 8,
  borderWidth: 1,
  borderColor: token("input"),
  borderRadius: 8,
};

export function SitePanel(props: SitePanelProps) {
  const site = signal<Site | null>(null);
  const title = signal(props.artifact.title);
  const description = signal("");
  const loading = signal(true);
  const busy = signal(false);
  const message = signal<string | null>(null);

  const load = async (): Promise<void> => {
    loading.set(true);
    try {
      const current = await getArtifactSite(props.artifact.id);
      site.set(current);
      if (current) {
        title.set(current.title);
        description.set(current.description);
      }
    } catch (error) {
      message.set(describeError(error));
    } finally {
      loading.set(false);
    }
  };

  const publish = async (): Promise<void> => {
    message.set(null);
    busy.set(true);
    const updating = site() !== null;
    try {
      const published = await publishArtifactSite(props.artifact.id, {
        title: title().trim() || undefined,
        description: description().trim() || undefined,
      });
      site.set(published);
      title.set(published.title);
      description.set(published.description);
      message.set(updating ? "网站已更新" : "网站已发布");
    } catch (error) {
      message.set(describeError(error));
    } finally {
      busy.set(false);
    }
  };

  const unpublish = async (): Promise<void> => {
    message.set(null);
    busy.set(true);
    try {
      await unpublishArtifactSite(props.artifact.id);
      site.set(null);
      message.set("网站已下线");
    } catch (error) {
      message.set(describeError(error));
    } finally {
      busy.set(false);
    }
  };

  const copy = async (): Promise<void> => {
    const current = site();
    if (!current) return;
    try {
      const result = await Clipboard.writeText(publicSiteUrl(current));
      message.set(result === "failed" ? "复制失败" : "网站链接已复制");
    } catch (error) {
      message.set(describeError(error));
    }
  };

  void load();

  return (
    <Dialog closeOnBackdropPress={true}
      testID="site-dialog"
      open={true}
      onOpenChange={({ open }) => {
        if (!open) props.onClose();
      }}
      animation="fade"
      backdropClass="bg-black/30"
      accessibilityLabel="发布网站"
      class="m-auto w-[560px] gap-3 rounded-(--radius) bg-background p-4"
      style={{ maxWidth: "95%" }}
    >
      <View class="flex-row items-center justify-between gap-3">
        <View class="gap-0.5">
          <Text class="text-base font-semibold text-foreground">
            网站 · {props.artifact.title}
          </Text>
          <Text class="text-xs text-muted-foreground">
            发布当前已保存的 Canvas 内容为稳定公开网址；html 语言按网页渲染，其他类型按文本页面渲染。
          </Text>
        </View>
        <Button
          testID="site-close"
          onPress={props.onClose}
          class="rounded-(--radius) border border-border px-2 py-1 active:bg-muted"
        >
          <Text class="text-xs text-foreground">关闭</Text>
        </Button>
      </View>

      <If when={loading()}>
        <Text testID="site-loading" class="text-xs text-muted-foreground">
          正在读取网站状态…
        </Text>
      </If>

      <Input
        testID="site-title"
        value={title()}
        onChange={({ value }) => title.set(value)}
        placeholder="网站标题"
        style={fieldStyle}
      />
      <Input
        testID="site-description"
        value={description()}
        onChange={({ value }) => description.set(value)}
        placeholder="网站描述（可选）"
        style={fieldStyle}
      />

      <If when={site()}>
        {(current) => (
          <View class="gap-2 rounded-(--radius) border border-primary/30 bg-primary/5 p-3">
            <Text class="text-xs text-muted-foreground">
              已发布 · 画布版本 {current().artifact_version}
            </Text>
            <TextView
              testID="site-url"
              markdown={publicSiteUrl(current())}
              selectable
              class="text-xs text-foreground"
            />
            <View class="flex-row items-center gap-2">
              <Button
                testID="site-copy"
                onPress={() => {
                  void copy();
                }}
                class="rounded-(--radius) border border-border bg-background px-2 py-1 active:bg-muted"
              >
                <Text class="text-xs text-foreground">复制链接</Text>
              </Button>
              <Button
                testID="site-open"
                onPress={() => {
                  const currentSite = site();
                  if (currentSite) void openUrl(publicSiteUrl(currentSite));
                }}
                class="rounded-(--radius) border border-border bg-background px-2 py-1 active:bg-muted"
              >
                <Text class="text-xs text-foreground">打开网站</Text>
              </Button>
            </View>
          </View>
        )}
      </If>

      <View class="flex-row flex-wrap items-center gap-2">
        <Button
          testID="site-publish"
          disabled={busy() || loading()}
          onPress={() => {
            void publish();
          }}
          class="rounded-(--radius) bg-primary px-3 py-2 active:bg-primary/90 disabled:opacity-50"
        >
          <Text class="text-sm text-primary-foreground">
            {busy() ? "处理中…" : site() ? "更新网站" : "发布网站"}
          </Text>
        </Button>
        <If when={Boolean(site())}>
          <Button
            testID="site-unpublish"
            disabled={busy()}
            onPress={() => {
              void unpublish();
            }}
            class="rounded-(--radius) border border-border px-3 py-2 active:bg-destructive/10 disabled:opacity-50"
          >
            <Text class="text-sm text-destructive">下线网站</Text>
          </Button>
        </If>
      </View>

      <If when={message()}>
        {(text) => (
          <Text testID="site-message" class="text-xs text-muted-foreground">
            {text()}
          </Text>
        )}
      </If>
    </Dialog>
  );
}
