import { AudioPlayer, cleanup, Clipboard, Image, openUrl, Scroll, signal, Text, Video, View } from "nsh";
import { Button } from "nsh/base";

import { listMedia } from "../api";
import type { MediaItem } from "../api";
import { describeError } from "../format";

function formatBytes(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
}

function kindLabel(kind: MediaItem["kind"]): string {
  switch (kind) {
    case "image":
      return "图片";
    case "video":
      return "视频";
    case "audio":
      return "音频";
  }
}

function formatDate(raw: string): string {
  const parsed = new Date(raw);
  return Number.isNaN(parsed.getTime()) ? raw : parsed.toLocaleString();
}

/** Generated images, videos and audio of the active space. */
export function MediaPanel() {
  const items = signal<MediaItem[]>([]);
  const loading = signal(false);
  const message = signal<string | null>(null);
  let player: AudioPlayer | null = null;

  const load = async (): Promise<void> => {
    loading.set(true);
    message.set(null);
    try {
      items.set(await listMedia({ limit: 100 }));
    } catch (error) {
      message.set(describeError(error));
    } finally {
      loading.set(false);
    }
  };

  void load();
  cleanup(() => {
    player?.dispose();
    player = null;
  });

  const playAudio = async (url: string): Promise<void> => {
    player?.dispose();
    try {
      player = new AudioPlayer(url);
      await player.play();
    } catch (error) {
      message.set(describeError(error));
    }
  };

  const copyLink = async (url: string): Promise<void> => {
    try {
      const result = await Clipboard.writeText(url);
      message.set(result === "failed" ? "复制失败" : "媒体链接已复制");
    } catch (error) {
      message.set(describeError(error));
    }
  };

  return (
    <Scroll style={{ flex: 1 }} contentStyle={{ padding: 12, gap: 12 }}>
      <View class="flex-row items-center justify-between gap-2">
        <View class="gap-1">
          <Text class="text-sm font-medium text-foreground">媒体库</Text>
          <Text class="text-xs text-muted-foreground">
            当前空间生成的图片、视频与音频（{items().length}）
          </Text>
        </View>
        <Button
          testID="media-refresh"
          onPress={() => {
            void load();
          }}
          class="rounded-(--radius) border border-border px-2 py-1 active:bg-muted"
        >
          <Text class="text-xs text-foreground">{loading() ? "加载中…" : "刷新"}</Text>
        </Button>
      </View>

      <If when={message()}>
        {(text) => (
          <Text testID="media-message" class="text-xs text-muted-foreground">
            {text()}
          </Text>
        )}
      </If>

      <If when={!loading() && items().length === 0}>
        <Text testID="media-empty" class="text-sm text-muted-foreground">
          还没有生成的图片、视频或音频
        </Text>
      </If>

      <View class="flex-row flex-wrap gap-3">
        <Each of={items()} key={(item) => item.id}>
          {(item) => (
            <View
              testID={`media-item-${item().id}`}
              class="w-[220px] gap-2 rounded-(--radius) border border-border bg-background p-2"
            >
              <If when={item().kind === "image"}>
                <Image
                  src={item().url}
                  style={{ width: 204, height: 136, borderRadius: 6 }}
                />
              </If>
              <If when={item().kind === "video"}>
                <Video
                  src={item().url}
                  controls
                  style={{ width: 204, height: 115, borderRadius: 6 }}
                />
              </If>
              <If when={item().kind === "audio"}>
                <Button
                  testID={`media-play-${item().id}`}
                  onPress={() => {
                    void playAudio(item().url);
                  }}
                  class="items-center justify-center rounded-(--radius) bg-primary/10 py-3 active:bg-primary/20"
                >
                  <Text class="text-sm text-primary">播放音频</Text>
                </Button>
              </If>
              <View class="gap-0.5">
                <Text class="text-xs font-medium text-foreground">
                  {kindLabel(item().kind)} · {item().mime}
                </Text>
                <Text class="text-[11px] text-muted-foreground">
                  {formatBytes(item().byte_size)} · {formatDate(item().created_at)}
                </Text>
              </View>
              <View class="flex-row items-center gap-2">
                <Button
                  testID={`media-open-${item().id}`}
                  onPress={() => {
                    void openUrl(item().url).catch(() => {});
                  }}
                  class="rounded-(--radius) border border-border px-2 py-1 active:bg-muted"
                >
                  <Text class="text-[11px] text-foreground">打开</Text>
                </Button>
                <Button
                  testID={`media-copy-${item().id}`}
                  onPress={() => {
                    void copyLink(item().url);
                  }}
                  class="rounded-(--radius) border border-border px-2 py-1 active:bg-muted"
                >
                  <Text class="text-[11px] text-foreground">复制链接</Text>
                </Button>
              </View>
            </View>
          )}
        </Each>
      </View>
    </Scroll>
  );
}
