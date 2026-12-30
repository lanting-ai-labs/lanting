import { Picker, Scroll, signal, Text, View } from "nsh";
import { AlertDialog, Button } from "nsh/base";

import { deleteUserFile, listUserFiles, uploadUserFile } from "../api";
import type { UserFile } from "../api";
import { describeError, formatBytes } from "../format";
import { libraryFileMime } from "../file-types";

export interface FileLibraryPanelProps {
  compact?: boolean;
  onAttach?: (file: UserFile) => void;
}

function kindLabel(kind: UserFile["kind"]): string {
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

export function FileLibraryPanel(props: FileLibraryPanelProps) {
  const files = signal<UserFile[]>([]);
  const busy = signal(false);
  const message = signal<string | null>(null);

  const load = async (): Promise<void> => {
    try {
      files.set(await listUserFiles({ limit: 200 }));
    } catch (error) {
      message.set(describeError(error));
    }
  };

  const upload = async (): Promise<void> => {
    message.set(null);
    busy.set(true);
    try {
      const picked = await Picker.pickFiles({
        multiple: true,
        limit: 5,
        maxSize: 25 * 1024 * 1024,
        filters: [
          {
            name: "Files",
            extensions: [
              "txt", "md", "json", "csv", "yaml", "yml", "toml", "xml",
              "rs", "ts", "tsx", "js", "py", "html", "css", "sql",
              "pdf", "docx", "pptx", "xlsx", "htm",
              "png", "jpg", "jpeg", "webp", "gif",
              "mp3", "wav", "m4a", "ogg", "webm", "flac", "aac",
              "mp4", "mov", "m4v", "mkv", "avi", "mpeg", "mpg", "ogv",
            ],
          },
        ],
      });
      const uploaded: UserFile[] = [];
      for (const item of picked) {
        if (!item.file || item.status === "tooLarge") {
          message.set(`文件 ${item.name} 超过 25 MB，未上传`);
          continue;
        }
        const bytes = new Uint8Array(await item.file.arrayBuffer());
        const mime = libraryFileMime(item.type || "", item.name);
        uploaded.push(await uploadUserFile({ name: item.name, mime, bytes }));
      }
      if (uploaded.length > 0) {
        files.update((items) => [...uploaded, ...items]);
        message.set(`已上传 ${uploaded.length} 个文件`);
      }
    } catch (error) {
      message.set(describeError(error));
    } finally {
      busy.set(false);
    }
  };

  const remove = async (file: UserFile): Promise<void> => {
    const result = await AlertDialog.show({
      closeOnBackdropPress: true,
      title: "删除文件？",
      description: `${file.name} 将从文件库和对象存储中删除。`,
      actions: [
        { id: "cancel", label: "取消", role: "cancel" },
        { id: "delete", label: "删除", role: "destructive" },
      ],
    });
    if (result.action !== "delete") return;
    message.set(null);
    busy.set(true);
    try {
      await deleteUserFile(file.id);
      files.update((items) => items.filter((item) => item.id !== file.id));
    } catch (error) {
      message.set(describeError(error));
    } finally {
      busy.set(false);
    }
  };

  void load();

  return (
    <View class="gap-2">
      <View class="flex-row items-center justify-between gap-2">
        <Text class="text-sm font-medium text-foreground">文件库</Text>
        <View class="flex-row items-center gap-1">
          <Button
            testID="file-library-upload"
            disabled={busy()}
            onPress={() => {
              void upload();
            }}
            class="rounded-(--radius) bg-primary px-2 py-1 active:bg-primary/90 disabled:opacity-50"
          >
            <Text class="text-xs text-primary-foreground">上传</Text>
          </Button>
          <Button
            testID="file-library-refresh"
            disabled={busy()}
            onPress={() => {
              void load();
            }}
            class="rounded-(--radius) border border-border px-2 py-1 active:bg-muted disabled:opacity-50"
          >
            <Text class="text-xs text-foreground">刷新</Text>
          </Button>
        </View>
      </View>
      <If when={message()}>
        {(text) => (
          <Text testID="file-library-message" class="text-xs text-muted-foreground">
            {text()}
          </Text>
        )}
      </If>
      <Scroll
        style={{ maxHeight: props.compact ? 240 : 520 }}
        contentStyle={{ gap: 6 }}
      >
        <Each of={files()} key={(file) => file.id}>
          {(file) => (
            <View
              testID={`file-library-row-${file().id}`}
              class="flex-row items-center gap-2 border-b border-border py-2"
            >
              <View class="flex-1">
                <Text class="text-sm text-foreground" style={{ numberOfLines: 1 }}>
                  {file().name}
                </Text>
                <Text class="text-xs text-muted-foreground">
                  {kindLabel(file().kind)} · {file().mime} · {formatBytes(file().byte_size)}
                </Text>
              </View>
              <If when={Boolean(props.onAttach)}>
                <Button
                  testID={`file-library-attach-${file().id}`}
                  onPress={() => props.onAttach?.(file())}
                  class="rounded-(--radius) bg-primary/10 px-2 py-1 active:bg-primary/20"
                >
                  <Text class="text-xs text-primary">使用</Text>
                </Button>
              </If>
              <Button
                testID={`file-library-delete-${file().id}`}
                disabled={busy()}
                onPress={() => {
                  void remove(file());
                }}
                class="rounded-(--radius) px-2 py-1 active:bg-muted disabled:opacity-50"
              >
                <Text class="text-xs text-destructive">删除</Text>
              </Button>
            </View>
          )}
        </Each>
        <If when={files().length === 0}>
          <Text class="text-xs text-muted-foreground">
            暂无文件。上传后可跨会话复用。
          </Text>
        </If>
      </Scroll>
    </View>
  );
}
