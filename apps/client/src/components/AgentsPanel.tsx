import { Scroll, signal, Text, View } from "nsh";
import { AlertDialog, Button, Checkbox, Input } from "nsh/base";

import {
  createAgent,
  deleteAgent,
  installAgentTemplate,
  listAgents,
  listAgentTemplates,
  updateAgent,
} from "../api";
import type { Agent, AgentTemplate } from "../api";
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
  const editingId = signal<string | null>(null);
  const name = signal("");
  const model = signal("mock-model");
  const prompt = signal("");
  const tools = signal("");
  const skills = signal("");
  const budget = signal("");
  const enabled = signal(true);
  const templates = signal<AgentTemplate[]>([]);
  const message = signal<string | null>(null);
  const busy = signal(false);

  const load = async (): Promise<void> => {
    try {
      agents.set(await listAgents());
      templates.set(await listAgentTemplates());
    } catch (error) {
      message.set(describeError(error));
    }
  };

  const resetForm = (): void => {
    editingId.set(null);
    name.set("");
    model.set("mock-model");
    prompt.set("");
    tools.set("");
    skills.set("");
    budget.set("");
    enabled.set(true);
  };

  const startEdit = (agent: Agent): void => {
    editingId.set(agent.id);
    name.set(agent.name);
    model.set(agent.model);
    prompt.set(agent.system_prompt ?? "");
    tools.set(agent.tools.join(", "));
    skills.set(agent.skills.join(", "));
    const currentBudget = agent.budget;
    budget.set(
      currentBudget &&
        typeof currentBudget === "object" &&
        Object.keys(currentBudget as Record<string, unknown>).length > 0
        ? JSON.stringify(currentBudget)
        : "",
    );
    enabled.set(agent.enabled);
  };

  const save = async (): Promise<void> => {
    if (!name().trim() || !model().trim()) return;
    message.set(null);
    busy.set(true);
    try {
      let parsedBudget: unknown;
      if (budget().trim()) {
        parsedBudget = JSON.parse(budget());
      }
      const input = {
        name: name().trim(),
        model: model().trim(),
        system_prompt: prompt().trim() || undefined,
        tools: tools()
          .split(/[\s,]+/)
          .map((item) => item.trim())
          .filter(Boolean),
        skills: skills()
          .split(/[\s,]+/)
          .map((item) => item.trim())
          .filter(Boolean),
        budget: parsedBudget,
      };
      const id = editingId();
      if (id) {
        const updated = await updateAgent(id, { ...input, enabled: enabled() });
        agents.update((items) =>
          items.map((item) => (item.id === id ? updated : item)),
        );
      } else {
        const created = await createAgent(input);
        agents.update((items) => [created, ...items]);
      }
      resetForm();
    } catch (error) {
      message.set(describeError(error));
    } finally {
      busy.set(false);
    }
  };

  const installTemplate = async (template: AgentTemplate): Promise<void> => {
    message.set(null);
    busy.set(true);
    try {
      const installed = await installAgentTemplate(template.id);
      agents.update((items) => [...installed, ...items]);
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
        <Text class="text-sm font-medium text-foreground">
          {editingId() ? "编辑 Agent" : "新建 Agent"}
        </Text>
        <Input
          testID="agent-name-input"
          value={name()}
          onChange={({ value }) => name.set(value)}
          placeholder="名称（如 researcher）"
          style={fieldStyle}
        />
        <Input
          testID="agent-tools-input"
          value={tools()}
          onChange={({ value }) => tools.set(value)}
          placeholder="工具白名单（逗号分隔）"
          autoCapitalize="none"
          autoCorrect={false}
          style={fieldStyle}
        />
        <Input
          testID="agent-skills-input"
          value={skills()}
          onChange={({ value }) => skills.set(value)}
          placeholder="Skill 白名单（逗号分隔）"
          autoCapitalize="none"
          autoCorrect={false}
          style={fieldStyle}
        />
        <Input
          testID="agent-budget-input"
          value={budget()}
          onChange={({ value }) => budget.set(value)}
          placeholder='预算 JSON（如 {"max_steps":8}）'
          autoCapitalize="none"
          autoCorrect={false}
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
        <If when={editingId()}>
          <Checkbox
            testID="agent-enabled"
            checked={enabled()}
            onChange={({ checked }) => enabled.set(checked)}
            class="flex-row items-center gap-2 py-1"
            indicatorClass="h-4 w-4 items-center justify-center rounded border border-input checked:border-primary checked:bg-primary"
            indicator={<Text class="text-xs text-primary-foreground">✓</Text>}
          >
            <Text class="text-sm text-foreground">启用 Agent</Text>
          </Checkbox>
        </If>
        <Button
          testID="agent-create"
          onPress={() => {
            void save();
          }}
          disabled={busy() || !name().trim() || !model().trim()}
          class="items-center rounded-(--radius) bg-primary px-3 py-2 active:bg-primary/90 disabled:opacity-50"
        >
          <Text class="text-sm text-primary-foreground">
            {editingId() ? "保存修改" : "创建"}
          </Text>
        </Button>
        <If when={editingId()}>
          <Button
            testID="agent-cancel-edit"
            onPress={resetForm}
            class="items-center rounded-(--radius) border border-border px-3 py-2 active:bg-muted"
          >
            <Text class="text-sm text-foreground">取消编辑</Text>
          </Button>
        </If>
        <If when={message()}>
          {(text) => (
            <Text testID="agent-error" class="text-xs text-destructive">
              {text()}
            </Text>
          )}
        </If>
      </View>

      <View class="gap-2 rounded-(--radius) border border-border p-3">
        <Text class="text-sm font-medium text-foreground">团队模板</Text>
        <Each of={templates()} key={(template) => template.id}>
          {(template) => (
            <View class="gap-1">
              <View class="flex-row items-center gap-2">
                <View class="flex-1">
                  <Text class="text-sm text-foreground">{template().name}</Text>
                  <Text class="text-xs text-muted-foreground">
                    {template().agents.map((item) => item.name).join(" · ")}
                  </Text>
                </View>
                <Button
                  testID={`agent-template-${template().id}`}
                  onPress={() => {
                    void installTemplate(template());
                  }}
                  disabled={busy()}
                  class="rounded-(--radius) bg-primary/10 px-2 py-1 active:bg-primary/20 disabled:opacity-50"
                >
                  <Text class="text-xs text-primary">安装</Text>
                </Button>
              </View>
            </View>
          )}
        </Each>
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
              <Text class="text-xs text-muted-foreground" style={{ numberOfLines: 1 }}>
                {agent().tools.length > 0 ? agent().tools.join(", ") : "无工具白名单"}
              </Text>
            </View>
            <View class="flex-row items-center gap-1">
              <Button
                testID={`agent-edit-${agent().id}`}
                onPress={() => startEdit(agent())}
                class="rounded-(--radius) px-2 py-1 active:bg-muted"
              >
                <Text class="text-xs text-foreground">编辑</Text>
              </Button>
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
          </View>
        )}
      </Each>
    </Scroll>
  );
}
