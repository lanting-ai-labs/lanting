import { Scroll, signal, Text, View } from "nsh";
import { AlertDialog, Button, Input } from "nsh/base";

import { createAgent, deleteAgent, listAgents } from "../api";
import type { Agent } from "../api";
import { describeError } from "../format";

const fieldStyle = {
  paddingHorizontal: 10,
  paddingVertical: 8,
  borderWidth: 1,
  borderColor: "#d0d7de",
  borderRadius: 8,
};

export function AgentsPanel() {
  const agents = signal<Agent[]>([]);
  const name = signal("");
  const model = signal("mock-model");
  const prompt = signal("");
  const message = signal<string | null>(null);
  const busy = signal(false);

  const load = async (): Promise<void> => {
    try {
      agents.set(await listAgents());
    } catch (error) {
      message.set(describeError(error));
    }
  };

  const add = async (): Promise<void> => {
    if (!name().trim() || !model().trim()) return;
    message.set(null);
    busy.set(true);
    try {
      const created = await createAgent({
        name: name().trim(),
        model: model().trim(),
        system_prompt: prompt().trim() || undefined,
      });
      agents.update((items) => [created, ...items]);
      name.set("");
      prompt.set("");
    } catch (error) {
      message.set(describeError(error));
    } finally {
      busy.set(false);
    }
  };

  const remove = async (agent: Agent): Promise<void> => {
    const result = await AlertDialog.show({
      title: "删除 Agent？",
      description: agent.name,
      actions: [
        { id: "cancel", label: "取消", role: "cancel" },
        { id: "delete", label: "删除", role: "destructive" },
      ],
    });
    if (result.action !== "delete") return;
    try {
      await deleteAgent(agent.id);
      agents.update((items) => items.filter((item) => item.id !== agent.id));
    } catch (error) {
      message.set(describeError(error));
    }
  };

  void load();

  return (
    <Scroll style={{ flex: 1 }} contentStyle={{ padding: 12, gap: 12 }}>
      <View class="gap-2 rounded-(--radius) border border-border p-3">
        <Text class="text-sm font-medium text-foreground">新建 Agent</Text>
        <Input
          testID="agent-name-input"
          value={name()}
          onChange={({ value }) => name.set(value)}
          placeholder="名称（如 researcher）"
          style={fieldStyle}
        />
        <Input
          testID="agent-model-input"
          value={model()}
          onChange={({ value }) => model.set(value)}
          placeholder="模型"
          style={fieldStyle}
        />
        <Input
          testID="agent-prompt-input"
          value={prompt()}
          onChange={({ value }) => prompt.set(value)}
          placeholder="系统提示（可选）"
          style={fieldStyle}
        />
        <Button
          testID="agent-create"
          onPress={() => {
            void add();
          }}
          disabled={busy() || !name().trim() || !model().trim()}
          class="items-center rounded-(--radius) bg-primary px-3 py-2 active:bg-primary/90 disabled:opacity-50"
        >
          <Text class="text-sm text-primary-foreground">创建</Text>
        </Button>
        <If when={message()}>
          {(text) => (
            <Text testID="agent-error" class="text-xs text-destructive">
              {text()}
            </Text>
          )}
        </If>
      </View>

      <Each of={agents()} key={(agent) => agent.id}>
        {(agent) => (
          <View
            testID={`agent-row-${agent().id}`}
            class="flex-row items-center justify-between rounded-(--radius) border border-border p-2"
          >
            <View class="flex-1">
              <Text class="text-sm text-foreground">{agent().name}</Text>
              <Text class="text-xs text-muted-foreground">{agent().model}</Text>
            </View>
            <Button
              testID={`agent-delete-${agent().id}`}
              onPress={() => {
                void remove(agent());
              }}
              class="rounded-(--radius) px-2 py-1 active:bg-muted"
            >
              <Text class="text-xs text-destructive">删除</Text>
            </Button>
          </View>
        )}
      </Each>
    </Scroll>
  );
}
