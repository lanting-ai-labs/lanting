import { Clipboard, openUrl, signal, Text, token, View } from "nsh";
import { Button, Checkbox, Editor, Input } from "nsh/base";

import {
  addMyPublicProfileSite,
  getMyPublicProfile,
  removeMyPublicProfileSite,
  updateMyPublicProfile,
} from "../api";
import type { MyPublicProfile, PublicProfileSite } from "../api";
import { apiBaseUrl } from "../config";
import { describeError } from "../format";

const fieldStyle = {
  paddingHorizontal: 10,
  paddingVertical: 8,
  borderWidth: 1,
  borderColor: token("input"),
  borderRadius: 8,
};

function suggestedSlug(displayName: string): string {
  const slug = displayName
    .normalize("NFKD")
    .replace(/[\u0300-\u036f]/g, "")
    .toLowerCase()
    .replace(/[^a-z0-9]+/g, "-")
    .replace(/^-+|-+$/g, "")
    .replace(/-{2,}/g, "-")
    .slice(0, 32);
  return slug.length >= 3 ? slug : "creator";
}

export interface PublicProfilePanelProps {
  onUpdated?: () => void;
}

export function PublicProfilePanel(props: PublicProfilePanelProps = {}) {
  const profile = signal<MyPublicProfile | null>(null);
  const slug = signal("");
  const bio = signal("");
  const isPublic = signal(false);
  const selectedSiteIds = signal<string[]>([]);
  const message = signal<string | null>(null);
  const saved = signal(false);
  const busy = signal(false);
  const siteBusy = signal<string | null>(null);

  const applyProfile = (current: MyPublicProfile): void => {
    profile.set(current);
    slug.set(current.slug || suggestedSlug(current.display_name));
    bio.set(current.bio);
    isPublic.set(current.is_public);
    selectedSiteIds.set(current.sites.map((site) => site.id));
  };

  const load = async (): Promise<void> => {
    try {
      applyProfile(await getMyPublicProfile());
    } catch (error) {
      message.set(describeError(error));
    }
  };

  const save = async (): Promise<void> => {
    const normalizedSlug = slug().trim();
    if (!normalizedSlug) {
      message.set("请填写公开资料地址");
      return;
    }
    message.set(null);
    saved.set(false);
    busy.set(true);
    try {
      const updated = await updateMyPublicProfile({
        slug: normalizedSlug,
        bio: bio().trim(),
        is_public: isPublic(),
      });
      applyProfile(updated);
      saved.set(true);
      props.onUpdated?.();
    } catch (error) {
      message.set(describeError(error));
    } finally {
      busy.set(false);
    }
  };

  const toggleSite = async (
    site: PublicProfileSite,
    checked: boolean,
  ): Promise<void> => {
    message.set(null);
    siteBusy.set(site.id);
    try {
      const updated = checked
        ? await addMyPublicProfileSite(site.id)
        : await removeMyPublicProfileSite(site.id);
      applyProfile(updated);
      message.set(checked ? `已展示“${site.title}”` : `已移除“${site.title}”`);
    } catch (error) {
      message.set(describeError(error));
    } finally {
      siteBusy.set(null);
    }
  };

  const publicUrl = (): string => {
    const path = profile()?.path;
    return path ? `${apiBaseUrl().replace(/\/+$/, "")}${path}` : "";
  };

  const copyLink = async (): Promise<void> => {
    const url = publicUrl();
    if (!url) return;
    try {
      const result = await Clipboard.writeText(url);
      message.set(result === "failed" ? "复制失败" : "公开资料链接已复制");
    } catch (error) {
      message.set(describeError(error));
    }
  };

  void load();

  return (
    <View
      testID="public-profile-panel"
      class="gap-2 rounded-(--radius) border border-border p-3"
    >
      <Text class="text-sm font-medium text-foreground">公开资料</Text>
      <Input
        testID="public-profile-slug"
        value={slug()}
        onChange={({ value }) => {
          saved.set(false);
          slug.set(value);
        }}
        placeholder="公开资料地址，例如 ada-labs"
        autoCapitalize="none"
        autoCorrect={false}
        style={fieldStyle}
      />
      <View
        class="rounded-(--radius) border border-input"
        style={{ height: 90 }}
      >
        <Editor
          testID="public-profile-bio"
          value={bio()}
          onChange={({ value }) => {
            saved.set(false);
            bio.set(value);
          }}
          language="markdown"
          lineNumbers={false}
          softWrap
          placeholder="公开简介"
          style={{ flex: 1 }}
        />
      </View>
      <Checkbox
        testID="public-profile-public"
        checked={isPublic()}
        onChange={({ checked }) => {
          saved.set(false);
          isPublic.set(checked);
        }}
        class="flex-row items-center gap-2 py-1"
        indicatorClass="h-4 w-4 items-center justify-center rounded border border-input checked:border-primary checked:bg-primary"
        indicator={<Text class="text-xs text-primary-foreground">✓</Text>}
      >
        <Text class="text-sm text-foreground">公开资料页</Text>
      </Checkbox>
      <Button
        testID="public-profile-save"
        disabled={busy() || !slug().trim()}
        onPress={() => {
          void save();
        }}
        class="items-center rounded-(--radius) bg-primary px-3 py-2 active:bg-primary/90 disabled:opacity-50"
      >
        <Text class="text-sm text-primary-foreground">
          {busy() ? "保存中…" : "保存公开资料"}
        </Text>
      </Button>
      <If when={(profile()?.is_public ?? false) && Boolean(publicUrl())}>
        <View class="gap-2 rounded-(--radius) border border-primary/30 bg-primary/5 p-2">
          <Text testID="public-profile-url" class="text-xs text-foreground">
            {publicUrl()}
          </Text>
          <View class="flex-row items-center gap-2">
            <Button
              testID="public-profile-copy"
              onPress={() => {
                void copyLink();
              }}
              class="rounded-(--radius) border border-border bg-background px-2 py-1 active:bg-muted"
            >
              <Text class="text-xs text-foreground">复制链接</Text>
            </Button>
            <Button
              testID="public-profile-open"
              onPress={() => {
                const url = publicUrl();
                if (url) void openUrl(url);
              }}
              class="rounded-(--radius) border border-border bg-background px-2 py-1 active:bg-muted"
            >
              <Text class="text-xs text-foreground">打开资料页</Text>
            </Button>
          </View>
        </View>
      </If>
      <View class="gap-2 border-t border-border pt-2">
        <Text class="text-xs font-medium text-muted-foreground">精选 Sites</Text>
        <If when={(profile()?.available_sites.length ?? 0) === 0}>
          <Text testID="public-profile-no-sites" class="text-xs text-muted-foreground">
            暂无可展示的已发布 Site
          </Text>
        </If>
        <Each
          of={profile()?.available_sites ?? []}
          key={(site) => site.id}
        >
          {(site) => (
            <View class="gap-1 rounded-(--radius) border border-border p-2">
              <Checkbox
                testID={`public-profile-site-${site().id}`}
                checked={selectedSiteIds().includes(site().id)}
                disabled={siteBusy() === site().id}
                onChange={({ checked }) => {
                  void toggleSite(site(), checked);
                }}
                class="flex-row items-center gap-2"
                indicatorClass="h-4 w-4 items-center justify-center rounded border border-input checked:border-primary checked:bg-primary"
                indicator={<Text class="text-xs text-primary-foreground">✓</Text>}
              >
                <Text class="text-sm text-foreground">{site().title}</Text>
              </Checkbox>
              <Text class="text-[11px] text-muted-foreground" style={{ numberOfLines: 1 }}>
                {site().description || site().slug}
              </Text>
            </View>
          )}
        </Each>
      </View>
      <If when={saved()}>
        <Text testID="public-profile-saved" class="text-xs text-primary">
          公开资料已保存
        </Text>
      </If>
      <If when={message()}>
        {(text) => (
          <Text testID="public-profile-message" class="text-xs text-muted-foreground">
            {text()}
          </Text>
        )}
      </If>
    </View>
  );
}
