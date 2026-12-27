import { Scroll, signal, Text, View } from "nsh";
import { AlertDialog, Button, Input } from "nsh/base";

import {
  createTask,
  deleteTask,
  listTasks,
  triggerTask,
  updateTask,
} from "../api";
import type { ScheduledTask } from "../api";
import { describeError } from "../format";

const fieldStyle = {
  paddingHorizontal: 10,
  paddingVertical: 8,
  borderWidth: 1,
  borderColor: "#d0d7de",
  borderRadius: 8,
};

function formatTimestamp(raw?: string | null): string {
  if (!raw) return "尚未执行";
  const parsed = new Date(raw);
  return Number.isNaN(parsed.getTime()) ? raw : parsed.toLocaleString();
}

export function TasksPanel() {
  const tasks = signal<ScheduledTask[]>([]);
  const name = signal("");
  const prompt = signal("");
  const intervalMinutes = signal("60");
  const model = signal("");
  const editingId = signal<string | null>(null);
  const message = signal<string | null>(null);
  const busy = signal(false);

  const load = async (): Promise<void> => {
    try {
      tasks.set(await listTasks());
    } catch (error) {
      message.set(describeError(error));
    }
  };

  const resetForm = (): void => {
    name.set("");
    prompt.set("");
    intervalMinutes.set("60");
    model.set("");
    editingId.set(null);
  };

  const save = async (): Promise<void> => {
    const taskName = name().trim();
    const taskPrompt = prompt().trim();
    const interval = Number(intervalMinutes());
    if (!taskName || !taskPrompt) {
      message.set("请填写任务名称和提示词");
      return;
    }
    if (!Number.isInteger(interval) || interval < 5) {
      message.set("间隔必须是不小于 5 的整数分钟");
      return;
    }
    message.set(null);
    busy.set(true);
    try {
      const input = {
        name: taskName,
        prompt: taskPrompt,
        interval_minutes: interval,
        model: model().trim() || null,
      };
      const id = editingId();
      if (id) {
        const updated = await updateTask(id, input);
        tasks.update((list) => list.map((task) => (task.id === id ? updated : task)));
        message.set("任务已更新");
      } else {
        const created = await createTask({ ...input, enabled: true });
        tasks.update((list) => [created, ...list]);
        message.set("任务已创建");
      }
      resetForm();
    } catch (error) {
      message.set(describeError(error));
    } finally {
      busy.set(false);
    }
  };

  const startEdit = (task: ScheduledTask): void => {
    editingId.set(task.id);
    name.set(task.name);
    prompt.set(task.prompt);
    intervalMinutes.set(String(task.interval_minutes));
    model.set(task.model ?? "");
    message.set(null);
  };

  const toggle = async (task: ScheduledTask): Promise<void> => {
    try {
      const updated = await updateTask(task.id, { enabled: !task.enabled });
      tasks.update((list) => list.map((item) => (item.id === task.id ? updated : item)));
    } catch (error) {
      message.set(describeError(error));
    }
  };

  const runNow = async (task: ScheduledTask): Promise<void> => {
    try {
      const updated = await triggerTask(task.id);
      tasks.update((list) => list.map((item) => (item.id === task.id ? updated : item)));
      message.set("已加入立即执行队列");
    } catch (error) {
      message.set(describeError(error));
    }
  };

  const remove = async (task: ScheduledTask): Promise<void> => {
    const result = await AlertDialog.show({
      title: "删除定时任务？",
      description: `“${task.name}” 将不再自动运行。`,
      actions: [
        { id: "cancel", label: "取消", role: "cancel" },
        { id: "delete", label: "删除", role: "destructive" },
      ],
    });
    if (result.action !== "delete") return;
    try {
      await deleteTask(task.id);
      tasks.update((list) => list.filter((item) => item.id !== task.id));
    } catch (error) {
      message.set(describeError(error));
    }
  };

  void load();

  return (
    <Scroll style={{ flex: 1 }} contentStyle={{ padding: 12, gap: 12 }}>
      <View class="gap-2 rounded-(--radius) border border-border p-3">
        <Text class="text-sm font-medium text-foreground">
          {editingId() ? "编辑定时任务" : "新建定时任务"}
        </Text>
        <Input
          testID="task-name"
          value={name()}
          onChange={({ value }) => name.set(value)}
          placeholder="任务名称"
          style={fieldStyle}
        />
        <Input
          testID="task-prompt"
          value={prompt()}
          onChange={({ value }) => prompt.set(value)}
          placeholder="每次执行时发送的提示词"
          style={fieldStyle}
        />
        <View class="flex-row items-center gap-2">
          <Input
            testID="task-interval"
            value={intervalMinutes()}
            onChange={({ value }) => intervalMinutes.set(value)}
            placeholder="间隔分钟"
            keyboardType="numeric"
            style={{ ...fieldStyle, flex: 1 }}
          />
          <Input
            testID="task-model"
            value={model()}
            onChange={({ value }) => model.set(value)}
            placeholder="模型（可选）"
            autoCapitalize="none"
            autoCorrect={false}
            style={{ ...fieldStyle, flex: 1 }}
          />
        </View>
        <View class="flex-row items-center gap-2">
          <Button
            testID="task-save"
            disabled={busy()}
            onPress={() => {
              void save();
            }}
            class="rounded-(--radius) bg-primary px-3 py-2 active:bg-primary/90 disabled:opacity-50"
          >
            <Text class="text-sm text-primary-foreground">
              {editingId() ? "保存修改" : "创建任务"}
            </Text>
          </Button>
          <If when={Boolean(editingId())}>
            <Button
              testID="task-cancel-edit"
              onPress={resetForm}
              class="rounded-(--radius) border border-border px-3 py-2 active:bg-muted"
            >
              <Text class="text-sm text-foreground">取消</Text>
            </Button>
          </If>
        </View>
        <If when={message()}>
          {(text) => (
            <Text testID="task-message" class="text-xs text-muted-foreground">
              {text()}
            </Text>
          )}
        </If>
      </View>

      <View class="gap-2">
        <Text class="text-sm font-medium text-foreground">已安排</Text>
        <If when={tasks().length === 0}>
          <Text class="text-xs text-muted-foreground">暂无定时任务</Text>
        </If>
        <Each of={tasks()} key={(task) => task.id}>
          {(task) => (
            <View
              testID={`task-row-${task().id}`}
              class="gap-2 rounded-(--radius) border border-border p-3"
            >
              <View class="flex-row items-center justify-between gap-2">
                <Text class="flex-1 text-sm font-medium text-foreground">
                  {task().name}
                </Text>
                <Text class="text-xs text-muted-foreground">
                  {task().enabled ? "运行中" : "已暂停"}
                </Text>
              </View>
              <Text class="text-xs text-muted-foreground">
                每 {task().interval_minutes} 分钟 · 下次 {formatTimestamp(task().next_run_at)}
              </Text>
              <Text class="text-xs text-muted-foreground">
                {task().prompt}
              </Text>
              <View class="flex-row flex-wrap items-center gap-1">
                <Button
                  testID={`task-run-now-${task().id}`}
                  disabled={!task().enabled}
                  onPress={() => {
                    void runNow(task());
                  }}
                  class="rounded-(--radius) px-2 py-1 active:bg-muted disabled:opacity-50"
                >
                  <Text class="text-xs text-foreground">立即运行</Text>
                </Button>
                <Button
                  testID={`task-toggle-${task().id}`}
                  onPress={() => {
                    void toggle(task());
                  }}
                  class="rounded-(--radius) px-2 py-1 active:bg-muted"
                >
                  <Text class="text-xs text-foreground">
                    {task().enabled ? "暂停" : "启用"}
                  </Text>
                </Button>
                <Button
                  testID={`task-edit-${task().id}`}
                  onPress={() => startEdit(task())}
                  class="rounded-(--radius) px-2 py-1 active:bg-muted"
                >
                  <Text class="text-xs text-foreground">编辑</Text>
                </Button>
                <Button
                  testID={`task-delete-${task().id}`}
                  onPress={() => {
                    void remove(task());
                  }}
                  class="rounded-(--radius) px-2 py-1 active:bg-destructive/10"
                >
                  <Text class="text-xs text-destructive">删除</Text>
                </Button>
              </View>
            </View>
          )}
        </Each>
      </View>
    </Scroll>
  );
}
