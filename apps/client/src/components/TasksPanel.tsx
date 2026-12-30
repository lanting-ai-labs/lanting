import { Clipboard, Scroll, signal, Text, token, View } from "nsh";
import { AlertDialog, Button, Checkbox, Dialog, Input, Select } from "nsh/base";
import type { SelectItem } from "nsh/base";

import {
  createTask,
  createTaskWebhook,
  deleteTask,
  listModels,
  listTasks,
  revokeTaskWebhook,
  triggerTask,
  updateTask,
} from "../api";
import type { ModelInfo, ScheduledTask } from "../api";
import { apiBaseUrl } from "../config";
import { describeError, modelKey } from "../format";
import { ModelSelect } from "./ModelSelect";
import { TaskSharePanel } from "./TaskSharePanel";

const fieldStyle = {
  paddingHorizontal: 10,
  paddingVertical: 8,
  borderWidth: 1,
  borderColor: token("input"),
  borderRadius: 8,
};

const scheduleItems: SelectItem[] = [
  { value: "interval", title: "间隔重复" },
  { value: "once", title: "仅一次" },
  { value: "daily", title: "每天" },
  { value: "weekdays", title: "工作日" },
  { value: "weekly", title: "每周" },
  { value: "monthly", title: "每月" },
  { value: "webhook", title: "Webhook 触发" },
];

const weekdayItems = [
  { value: 1, label: "一" },
  { value: 2, label: "二" },
  { value: 3, label: "三" },
  { value: 4, label: "四" },
  { value: 5, label: "五" },
  { value: 6, label: "六" },
  { value: 7, label: "日" },
];

function localTimezone(): string {
  try {
    return Intl.DateTimeFormat().resolvedOptions().timeZone || "UTC";
  } catch {
    return "UTC";
  }
}

function formatTimestamp(raw?: string | null): string {
  if (!raw) return "尚未执行";
  const parsed = new Date(raw);
  return Number.isNaN(parsed.getTime()) ? raw : parsed.toLocaleString();
}

function localDateTimeInput(raw?: string | null): string {
  if (!raw) return "";
  const date = new Date(raw);
  if (Number.isNaN(date.getTime())) return "";
  const pad = (value: number): string => String(value).padStart(2, "0");
  return `${date.getFullYear()}-${pad(date.getMonth() + 1)}-${pad(date.getDate())}T${pad(date.getHours())}:${pad(date.getMinutes())}`;
}

function scheduleSummary(task: ScheduledTask): string {
  const timezone = task.timezone || "UTC";
  switch (task.schedule_kind) {
    case "once":
      return `仅一次 · ${formatTimestamp(task.run_at)}`;
    case "interval":
      return `每 ${task.interval_minutes ?? 5} 分钟`;
    case "daily":
      return `每天 ${task.run_time ?? "09:00"} · ${timezone}`;
    case "weekdays":
      return `工作日 ${task.run_time ?? "09:00"} · ${timezone}`;
    case "weekly": {
      const labels = weekdayItems
        .filter((item) => task.weekdays?.includes(item.value))
        .map((item) => item.label)
        .join("、");
      return `每周 ${labels || "—"} ${task.run_time ?? "09:00"} · ${timezone}`;
    }
    case "monthly":
      return `每月 ${task.day_of_month ?? 1} 日 ${task.run_time ?? "09:00"} · ${timezone}`;
    case "webhook":
      return "Webhook 触发";
  }
}

function taskWebhookUrl(path: string): string {
  return `${apiBaseUrl().replace(/\/+$/, "")}${path}`;
}

export function TasksPanel() {
  const tasks = signal<ScheduledTask[]>([]);
  const models = signal<ModelInfo[]>([]);
  const formOpen = signal(false);
  const name = signal("");
  const prompt = signal("");
  const scheduleKind = signal<ScheduledTask["schedule_kind"]>("interval");
  const intervalMinutes = signal("60");
  const timezone = signal(localTimezone());
  const runTime = signal("09:00");
  const runAt = signal("");
  const weekdays = signal<number[]>([]);
  const dayOfMonth = signal("1");
  const model = signal("");
  const editingId = signal<string | null>(null);
  const webhookLink = signal<{ taskId: string; url: string } | null>(null);
  const sharingTask = signal<ScheduledTask | null>(null);
  const message = signal<string | null>(null);
  const busy = signal(false);

  const load = async (): Promise<void> => {
    try {
      const [taskRows, modelRows] = await Promise.all([
        listTasks(),
        listModels().catch(() => []),
      ]);
      tasks.set(taskRows);
      models.set(modelRows);
    } catch (error) {
      message.set(describeError(error));
    }
  };

  const resetForm = (): void => {
    formOpen.set(false);
    name.set("");
    prompt.set("");
    scheduleKind.set("interval");
    intervalMinutes.set("60");
    timezone.set(localTimezone());
    runTime.set("09:00");
    runAt.set("");
    weekdays.set([]);
    dayOfMonth.set("1");
    model.set("");
    editingId.set(null);
  };

  const openCreate = (): void => {
    resetForm();
    message.set(null);
    formOpen.set(true);
  };

  const save = async (): Promise<void> => {
    const taskName = name().trim();
    const taskPrompt = prompt().trim();
    const kind = scheduleKind();
    const interval = Number(intervalMinutes());
    if (!taskName || !taskPrompt) {
      message.set("请填写任务名称和提示词");
      return;
    }
    if (kind === "interval" && (!Number.isInteger(interval) || interval < 5)) {
      message.set("间隔必须是不小于 5 的整数分钟");
      return;
    }
    if (kind !== "webhook" && !timezone().trim()) {
      message.set("请填写 IANA 时区");
      return;
    }
    if (kind === "weekly" && weekdays().length === 0) {
      message.set("每周任务至少选择一天");
      return;
    }
    const day = Number(dayOfMonth());
    if (kind === "monthly" && (!Number.isInteger(day) || day < 1 || day > 31)) {
      message.set("每月日期需为 1–31");
      return;
    }
    let runAtIso: string | undefined;
    if (kind === "once") {
      const parsed = new Date(runAt().trim());
      if (!runAt().trim() || Number.isNaN(parsed.getTime())) {
        message.set("请填写有效的一次性运行时间");
        return;
      }
      runAtIso = parsed.toISOString();
    }
    message.set(null);
    busy.set(true);
    try {
      const input = {
        name: taskName,
        prompt: taskPrompt,
        schedule_kind: kind,
        timezone: timezone().trim(),
        ...(kind === "interval" ? { interval_minutes: interval } : {}),
        ...(["daily", "weekdays", "weekly", "monthly"].includes(kind)
          ? { run_time: runTime().trim() }
          : {}),
        ...(kind === "weekly" ? { weekdays: weekdays() } : {}),
        ...(kind === "monthly" ? { day_of_month: day } : {}),
        ...(kind === "once" ? { run_at: runAtIso } : {}),
        model: model().trim() || null,
      };
      const id = editingId();
      let saved: ScheduledTask;
      if (id) {
        saved = await updateTask(id, input);
        tasks.update((list) => list.map((task) => (task.id === id ? saved : task)));
        message.set("任务已更新");
      } else {
        saved = await createTask({ ...input, enabled: true });
        tasks.update((list) => [saved, ...list]);
        message.set("任务已创建");
      }
      if (kind === "webhook" && !saved.webhook_configured) {
        try {
          const created = await createTaskWebhook(saved.id);
          webhookLink.set({
            taskId: saved.id,
            url: taskWebhookUrl(created.path),
          });
          tasks.update((list) =>
            list.map((task) =>
              task.id === saved.id
                ? {
                    ...task,
                    webhook_configured: true,
                    webhook_last_triggered_at: created.webhook.last_triggered_at ?? null,
                  }
                : task,
            ),
          );
          message.set("Webhook 任务已创建，请复制 URL");
        } catch (error) {
          message.set(describeError(error));
        }
      }
      resetForm();
    } catch (error) {
      message.set(describeError(error));
    } finally {
      busy.set(false);
    }
  };

  const startEdit = (task: ScheduledTask): void => {
    formOpen.set(true);
    editingId.set(task.id);
    name.set(task.name);
    prompt.set(task.prompt);
    scheduleKind.set(task.schedule_kind);
    intervalMinutes.set(String(task.interval_minutes ?? 60));
    timezone.set(task.timezone || "UTC");
    runTime.set(task.run_time ?? "09:00");
    runAt.set(localDateTimeInput(task.run_at));
    weekdays.set([...(task.weekdays ?? [])]);
    dayOfMonth.set(String(task.day_of_month ?? 1));
    model.set(task.model ?? "");
    message.set(null);
  };

  const modelLabel = (value?: string | null): string => {
    const selected = value?.trim();
    if (!selected) return "跟随工作区默认模型";
    const found = models().find(
      (model) => modelKey(model) === selected || model.id === selected,
    );
    return found ? found.display_name : selected;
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

  const createWebhook = async (task: ScheduledTask): Promise<void> => {
    message.set(null);
    busy.set(true);
    try {
      const created = await createTaskWebhook(task.id);
      webhookLink.set({ taskId: task.id, url: taskWebhookUrl(created.path) });
      tasks.update((list) =>
        list.map((item) =>
          item.id === task.id
            ? {
                ...item,
                webhook_configured: true,
                webhook_last_triggered_at: created.webhook.last_triggered_at ?? null,
              }
            : item,
        ),
      );
      message.set("Webhook URL 已生成，仅显示一次");
    } catch (error) {
      message.set(describeError(error));
    } finally {
      busy.set(false);
    }
  };

  const copyWebhook = async (): Promise<void> => {
    const link = webhookLink();
    if (!link) return;
    try {
      const result = await Clipboard.writeText(link.url);
      message.set(result === "failed" ? "复制失败" : "Webhook URL 已复制");
    } catch (error) {
      message.set(describeError(error));
    }
  };

  const revokeWebhook = async (task: ScheduledTask): Promise<void> => {
    const result = await AlertDialog.show({
      closeOnBackdropPress: true,
      title: "撤销 Webhook？",
      description: `“${task.name}” 的现有 Webhook URL 将立即失效。`,
      actions: [
        { id: "cancel", label: "取消", role: "cancel" },
        { id: "revoke", label: "确认撤销", role: "destructive" },
      ],
    });
    if (result.action !== "revoke") return;
    try {
      const revoked = await revokeTaskWebhook(task.id);
      tasks.update((list) =>
        list.map((item) =>
          item.id === task.id
            ? {
                ...item,
                webhook_configured: false,
                webhook_last_triggered_at:
                  revoked.last_triggered_at ?? item.webhook_last_triggered_at,
              }
            : item,
        ),
      );
      if (webhookLink()?.taskId === task.id) webhookLink.set(null);
      message.set("Webhook 已撤销");
    } catch (error) {
      message.set(describeError(error));
    }
  };

  const remove = async (task: ScheduledTask): Promise<void> => {
    const result = await AlertDialog.show({
      closeOnBackdropPress: true,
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
      if (webhookLink()?.taskId === task.id) webhookLink.set(null);
      if (sharingTask()?.id === task.id) sharingTask.set(null);
    } catch (error) {
      message.set(describeError(error));
    }
  };

  void load();

  return (
    <View class="flex-1 bg-background">
      <Scroll style={{ flex: 1 }} contentStyle={{ padding: 20, gap: 16 }}>
        <View class="flex-row items-center justify-between gap-2">
          <View class="gap-1">
            <Text class="text-[22px] font-semibold text-foreground">
              定时任务
            </Text>
            <Text class="text-xs text-muted-foreground">
              已安排 {tasks().length} 个任务 · 按计划自动运行提示词
            </Text>
          </View>
          <Button
            testID="task-new"
            onPress={openCreate}
            class="rounded-(--radius) bg-primary px-4 py-2.5 active:bg-primary/90"
          >
            <Text class="text-sm text-primary-foreground">新建任务</Text>
          </Button>
        </View>

        <If when={message()}>
          {(text) => (
            <Text testID="task-message" class="text-xs text-muted-foreground">
              {text()}
            </Text>
          )}
        </If>

        <If when={webhookLink()}>
          {(link) => (
            <View
              testID="task-webhook-card"
              class="gap-2 rounded-(--radius) border border-primary/30 bg-primary/5 p-3"
            >
              <Text class="text-sm font-medium text-foreground">
                Webhook URL（仅显示一次）
              </Text>
              <Text testID="task-webhook-url" class="text-xs text-muted-foreground">
                {link().url}
              </Text>
              <View class="flex-row items-center gap-2">
                <Button
                  testID="task-webhook-copy"
                  onPress={() => {
                    void copyWebhook();
                  }}
                  class="rounded-(--radius) bg-primary px-2 py-1 active:bg-primary/90"
                >
                  <Text class="text-xs text-primary-foreground">复制 URL</Text>
                </Button>
                <Button
                  testID="task-webhook-dismiss"
                  onPress={() => webhookLink.set(null)}
                  class="rounded-(--radius) border border-border px-2 py-1 active:bg-muted"
                >
                  <Text class="text-xs text-foreground">关闭</Text>
                </Button>
              </View>
            </View>
          )}
        </If>

        <If when={tasks().length === 0}>
          <View class="items-center gap-2 rounded-(--radius) border border-dashed border-border p-8">
            <Text class="text-sm text-foreground">暂无定时任务</Text>
            <Text class="text-xs text-muted-foreground">
              创建任务后，Lanting 会按计划自动执行提示词
            </Text>
          </View>
        </If>

        <Each of={tasks()} key={(task) => task.id}>
          {(task) => (
            <View
              testID={`task-row-${task().id}`}
              class="gap-3 rounded-(--radius) border border-border bg-card p-4"
            >
              <View class="flex-row items-center justify-between gap-2">
                <Text class="flex-1 text-sm font-semibold text-foreground">
                  {task().name}
                </Text>
                <Text
                  class={
                    task().enabled
                      ? "rounded-full bg-primary/10 px-2 py-0.5 text-[11px] text-primary"
                      : "rounded-full bg-muted px-2 py-0.5 text-[11px] text-muted-foreground"
                  }
                >
                  {task().enabled ? "运行中" : "已暂停"}
                </Text>
              </View>
              <View class="flex-row flex-wrap items-center gap-1.5">
                <Text class="rounded-full bg-secondary px-2 py-0.5 text-[11px] text-muted-foreground">
                  {scheduleSummary(task())}
                </Text>
                <Text class="rounded-full bg-secondary px-2 py-0.5 text-[11px] text-muted-foreground">
                  模型：{modelLabel(task().model)}
                </Text>
                <If when={task().schedule_kind !== "webhook"}>
                  <Text class="text-[11px] text-muted-foreground">
                    下次 {formatTimestamp(task().next_run_at)}
                  </Text>
                </If>
              </View>
              <Text
                class="text-xs text-muted-foreground"
                style={{ numberOfLines: 2 }}
              >
                {task().prompt}
              </Text>
              <If when={task().schedule_kind === "webhook" || task().webhook_configured}>
                <View class="gap-1 rounded-(--radius) bg-muted/40 px-2 py-1.5">
                  <Text
                    testID={`task-webhook-status-${task().id}`}
                    class="text-xs text-muted-foreground"
                  >
                    Webhook：{task().webhook_configured ? "已配置" : "未配置"}
                    {task().webhook_last_triggered_at
                      ? ` · 最近触发 ${formatTimestamp(task().webhook_last_triggered_at)}`
                      : ""}
                  </Text>
                  <View class="flex-row items-center gap-1">
                    <Button
                      testID={`task-webhook-manage-${task().id}`}
                      disabled={busy()}
                      onPress={() => {
                        void createWebhook(task());
                      }}
                      class="rounded-(--radius) border border-border px-2 py-1 active:bg-muted disabled:opacity-50"
                    >
                      <Text class="text-xs text-foreground">
                        {task().webhook_configured ? "轮换 URL" : "生成 URL"}
                      </Text>
                    </Button>
                    <If when={task().webhook_configured}>
                      <Button
                        testID={`task-webhook-revoke-${task().id}`}
                        onPress={() => {
                          void revokeWebhook(task());
                        }}
                        class="rounded-(--radius) px-2 py-1 active:bg-destructive/10"
                      >
                        <Text class="text-xs text-destructive">撤销</Text>
                      </Button>
                    </If>
                  </View>
                </View>
              </If>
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
                  testID={`task-share-${task().id}`}
                  onPress={() => sharingTask.set(task())}
                  class="rounded-(--radius) px-2 py-1 active:bg-muted"
                >
                  <Text class="text-xs text-foreground">分享</Text>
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
      </Scroll>

      <If when={formOpen()}>
        <Dialog closeOnBackdropPress={true}
          testID="task-form-dialog"
          open={true}
          onOpenChange={({ open }) => {
            if (!open) resetForm();
          }}
          animation="fade"
          backdropClass="bg-black/30"
          accessibilityLabel={editingId() ? "编辑定时任务" : "新建定时任务"}
          class="m-auto w-[520px] gap-3 rounded-2xl bg-background p-4"
          style={{ maxWidth: "95%" }}
        >
          <View class="flex-row items-center justify-between gap-2">
            <View class="gap-0.5">
              <Text class="text-base font-semibold text-foreground">
                {editingId() ? "编辑定时任务" : "新建定时任务"}
              </Text>
              <Text class="text-xs text-muted-foreground">
                设置触发时间与每次执行的提示词
              </Text>
            </View>
            <Button
              testID="task-form-close"
              onPress={resetForm}
              class="h-8 w-8 items-center justify-center rounded-lg active:bg-muted"
            >
              <Text class="text-base text-muted-foreground">×</Text>
            </Button>
          </View>

          <Scroll style={{ maxHeight: 520 }} contentStyle={{ gap: 12 }}>
            <View class="gap-2 rounded-(--radius) border border-border p-3">
              <Text class="text-xs font-semibold text-muted-foreground">
                基本信息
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
                multiline
                style={{ ...fieldStyle, minHeight: 72 }}
              />
            </View>

            <View class="gap-2 rounded-(--radius) border border-border p-3">
              <Text class="text-xs font-semibold text-muted-foreground">
                调度
              </Text>
              <Select
                items={scheduleItems}
                value={scheduleKind()}
                onChange={({ value }) =>
                  scheduleKind.set(value as ScheduledTask["schedule_kind"])
                }
                accessibilityLabel="调度类型"
                popupClass="rounded-(--radius) border border-border bg-popover p-1 shadow-md"
                backdropClass="bg-black/30"
                itemClass="rounded-(--radius) px-2 py-1.5 text-sm text-popover-foreground focus:bg-accent selected:font-medium"
                trigger={
                  <View
                    testID="task-schedule-kind"
                    class="flex-row items-center justify-between gap-2 rounded-(--radius) border border-input bg-background px-2.5 py-2 active:bg-accent"
                  >
                    <Text class="text-sm text-foreground">
                      {scheduleItems.find((item) => item.value === scheduleKind())?.title ??
                        "调度类型"}
                    </Text>
                    <Text class="text-xs text-muted-foreground">▾</Text>
                  </View>
                }
              />
              <If when={scheduleKind() === "interval"}>
                <Input
                  testID="task-interval"
                  value={intervalMinutes()}
                  onChange={({ value }) => intervalMinutes.set(value)}
                  placeholder="间隔分钟（至少 5）"
                  keyboardType="numeric"
                  style={fieldStyle}
                />
              </If>
              <If
                when={["daily", "weekdays", "weekly", "monthly"].includes(
                  scheduleKind(),
                )}
              >
                <View class="flex-row items-center gap-2">
                  <Input
                    testID="task-timezone"
                    value={timezone()}
                    onChange={({ value }) => timezone.set(value)}
                    placeholder="IANA 时区（如 Asia/Shanghai）"
                    autoCapitalize="none"
                    autoCorrect={false}
                    style={{ ...fieldStyle, flex: 1 }}
                  />
                  <Input
                    testID="task-run-time"
                    value={runTime()}
                    onChange={({ value }) => runTime.set(value)}
                    placeholder="HH:MM"
                    style={{ ...fieldStyle, width: 110 }}
                  />
                </View>
              </If>
              <If when={scheduleKind() === "weekly"}>
                <View class="flex-row flex-wrap items-center gap-2">
                  <Each of={weekdayItems} key={(item) => String(item.value)}>
                    {(item) => (
                      <Checkbox
                        testID={`task-weekday-${item().value}`}
                        checked={weekdays().includes(item().value)}
                        onChange={({ checked }) =>
                          weekdays.update((days) =>
                            checked
                              ? [...days, item().value]
                              : days.filter((day) => day !== item().value),
                          )
                        }
                        class="flex-row items-center gap-1"
                        indicatorClass="h-4 w-4 items-center justify-center rounded border border-input checked:border-primary checked:bg-primary"
                        indicator={
                          <Text class="text-xs text-primary-foreground">✓</Text>
                        }
                      >
                        <Text class="text-xs text-foreground">{item().label}</Text>
                      </Checkbox>
                    )}
                  </Each>
                </View>
              </If>
              <If when={scheduleKind() === "monthly"}>
                <Input
                  testID="task-day-of-month"
                  value={dayOfMonth()}
                  onChange={({ value }) => dayOfMonth.set(value)}
                  placeholder="每月日期（1–31）"
                  keyboardType="numeric"
                  style={fieldStyle}
                />
              </If>
              <If when={scheduleKind() === "once"}>
                <Input
                  testID="task-run-at"
                  value={runAt()}
                  onChange={({ value }) => runAt.set(value)}
                  placeholder="运行时间（如 2026-03-01T09:00）"
                  style={fieldStyle}
                />
              </If>
            </View>

            <View class="gap-2 rounded-(--radius) border border-border p-3">
              <Text class="text-xs font-semibold text-muted-foreground">
                模型
              </Text>
              <ModelSelect
                testID="task-model"
                value={model}
                onChange={(value) => model.set(value)}
                allowEmpty
                emptyLabel="跟随工作区默认模型"
                accessibilityLabel="任务模型"
              />
            </View>

            <If when={message()}>
              {(text) => (
                <Text class="text-xs text-destructive">{text()}</Text>
              )}
            </If>
          </Scroll>

          <View class="flex-row justify-end gap-2">
            <Button
              testID="task-cancel-edit"
              onPress={resetForm}
              class="rounded-(--radius) border border-border px-3 py-2 active:bg-muted"
            >
              <Text class="text-sm text-foreground">取消</Text>
            </Button>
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
          </View>
        </Dialog>
      </If>

      <If when={sharingTask()}>
        {(task) => (
          <TaskSharePanel
            task={task()}
            onClose={() => sharingTask.set(null)}
          />
        )}
      </If>
    </View>
  );
}
