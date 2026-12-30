import { Scroll, signal, Text, token, View } from "nsh";
import { AlertDialog, Button, Input } from "nsh/base";

import { createMemory, deleteMemory, listMemories, updateMemory } from "../api";
import type { Memory, MemoryScope } from "../api";
import { describeError } from "../format";

const fieldStyle = {
  paddingHorizontal: 10,
  paddingVertical: 8,
  borderWidth: 1,
  borderColor: token("input"),
  borderRadius: 8,
};

function scopeLabel(scope: MemoryScope): string {
  switch (scope) {
    case "user":
      return "个人";
    case "project":
      return "项目";
    default:
      return "空间";
  }
}

export interface MemoryPanelProps {
  onOpenSession?: (sessionId: string) => void;
}

export function MemoryPanel(props: MemoryPanelProps = {}) {
  const memories = signal<Memory[]>([]);
  const content = signal("");
  const scope = signal<MemoryScope>("user");
  const message = signal<string | null>(null);
  const busy = signal(false);

  const load = async (): Promise<void> => {
    try {
      memories.set(await listMemories());
    } catch (error) {
      message.set(describeError(error));
    }
  };

  const add = async (): Promise<void> => {
    const text = content().trim();
    if (!text) return;
    message.set(null);
    busy.set(true);
    try {
      const created = await createMemory({ scope: scope(), content: text });
      memories.update((items) => [created, ...items]);
      content.set("");
    } catch (error) {
      message.set(describeError(error));
    } finally {
      busy.set(false);
    }
  };

  const togglePin = async (memory: Memory): Promise<void> => {
    try {
      const updated = await updateMemory(memory.id, { pinned: !memory.pinned });
      memories.update((items) =>
        items
          .map((item) => (item.id === memory.id ? updated : item))
          .sort((a, b) => Number(b.pinned) - Number(a.pinned)),
      );
    } catch (error) {
      message.set(describeError(error));
    }
  };

  const remove = async (memory: Memory): Promise<void> => {
    const result = await AlertDialog.show({
      closeOnBackdropPress: true,
      title: "删除记忆？",
      description: memory.content,
      actions: [
        { id: "cancel", label: "取消", role: "cancel" },
        { id: "delete", label: "删除", role: "destructive" },
      ],
    });
    if (result.action !== "delete") return;
    try {
      await deleteMemory(memory.id);
      memories.update((items) => items.filter((item) => item.id !== memory.id));
    } catch (error) {
      message.set(describeError(error));
    }
  };

  void load();

  return (
    <Scroll style={{ flex: 1 }} contentStyle={{ padding: 20, gap: 16 }}>
      <View class="gap-2 rounded-(--radius) border border-border p-3">
        <Text class="text-sm font-medium text-foreground">新增长期记忆</Text>
        <Input
          testID="memory-content-input"
          value={content()}
          onChange={({ value }) => content.set(value)}
          placeholder="例如：回答尽量简洁"
          style={fieldStyle}
        />
        <View class="flex-row items-center gap-2">
          <Button
            testID="memory-scope"
            onPress={() => scope.set(scope() === "user" ? "space" : "user")}
            class="rounded-(--radius) border border-border px-2 py-1 active:bg-muted"
          >
            <Text class="text-xs text-foreground">范围：{scope() === "user" ? "个人" : "空间"}</Text>
          </Button>
          <Button
            testID="memory-add"
            onPress={() => {
              void add();
            }}
            disabled={busy() || content().trim().length === 0}
            class="flex-1 items-center rounded-(--radius) bg-primary px-3 py-2 active:bg-primary/90 disabled:opacity-50"
          >
            <Text class="text-sm text-primary-foreground">保存</Text>
          </Button>
        </View>
        <If when={message()}>
          {(text) => (
            <Text testID="memory-error" class="text-xs text-destructive">
              {text()}
            </Text>
          )}
        </If>
      </View>

      <If when={memories().length === 0} else={<View class="gap-2" />}>
        <Text class="text-sm text-muted-foreground">暂无记忆</Text>
      </If>
      <Each of={memories()} key={(memory) => memory.id}>
        {(memory) => (
          <View
            testID={`memory-row-${memory().id}`}
            class="gap-2 rounded-(--radius) border border-border p-2"
          >
            <Text class="text-sm text-foreground">{memory().content}</Text>
            <Text class="text-xs text-muted-foreground">
              {scopeLabel(memory().scope)} · {memory().pinned ? "已置顶" : "普通"}
            </Text>
            <View class="flex-row items-center gap-2">
              <If when={Boolean(memory().source_session_id)}>
                <Button
                  testID={`memory-source-${memory().id}`}
                  onPress={() => {
                    const sessionId = memory().source_session_id;
                    if (sessionId) props.onOpenSession?.(sessionId);
                  }}
                  class="rounded-(--radius) border border-border px-2 py-1 active:bg-muted"
                >
                  <Text class="text-xs text-foreground">来源会话</Text>
                </Button>
              </If>
              <Button
                testID={`memory-pin-${memory().id}`}
                onPress={() => {
                  void togglePin(memory());
                }}
                class="rounded-(--radius) border border-border px-2 py-1 active:bg-muted"
              >
                <Text class="text-xs text-foreground">{memory().pinned ? "取消置顶" : "置顶"}</Text>
              </Button>
              <Button
                testID={`memory-delete-${memory().id}`}
                onPress={() => {
                  void remove(memory());
                }}
                class="rounded-(--radius) px-2 py-1 active:bg-muted"
              >
                <Text class="text-xs text-destructive">删除</Text>
              </Button>
            </View>
          </View>
        )}
      </Each>
    </Scroll>
  );
}
