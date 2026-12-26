import { Scroll, signal, Text, View } from "nsh";
import { AlertDialog, Button, Input } from "nsh/base";

import {
  createMcpServer,
  deleteMcpServer,
  deleteSkill,
  importSkills,
  listMcpServers,
  listSkills,
  updateMcpServer,
} from "../api";
import type { McpServer, Skill } from "../api";
import { describeError } from "../format";
import {
  listInstalledExtensions,
  updateSkillExtension,
} from "../extensions";
import type { ExtensionInfo } from "nsh/extensions";

const fieldStyle = {
  paddingHorizontal: 10,
  paddingVertical: 8,
  borderWidth: 1,
  borderColor: "#d0d7de",
  borderRadius: 8,
};

function splitNames(value: string): string[] {
  return value
    .split(/[\s,]+/)
    .map((item) => item.trim())
    .filter((item, index, all) => item.length > 0 && all.indexOf(item) === index);
}

function splitArgs(value: string): string[] {
  return value
    .split(/\s+/)
    .map((item) => item.trim())
    .filter(Boolean);
}

export function IntegrationsPanel() {
  const servers = signal<McpServer[]>([]);
  const skills = signal<Skill[]>([]);
  const name = signal("");
  const transport = signal<"http" | "stdio">("http");
  const endpoint = signal("");
  const command = signal("");
  const args = signal("");
  const bearer = signal("");
  const allowedTools = signal("");
  const approval = signal<"auto" | "ask" | "deny">("ask");
  const repositoryUrl = signal("");
  const markdown = signal("");
  const message = signal<string | null>(null);
  const busy = signal(false);
  const extensions = signal<Array<ExtensionInfo & { installed: boolean }>>([]);
  const extensionFeed = signal("");
  const extensionMessage = signal<string | null>(null);

  const load = async (): Promise<void> => {
    try {
      const [serverList, skillList] = await Promise.all([listMcpServers(), listSkills()]);
      servers.set(serverList);
      skills.set(skillList);
    } catch (error) {
      message.set(describeError(error));
    }
  };

  const addServer = async (): Promise<void> => {
    if (!name().trim()) {
      message.set("请填写 MCP server 名称");
      return;
    }
    message.set(null);
    busy.set(true);
    try {
      const created = await createMcpServer({
        name: name().trim(),
        transport: transport(),
        endpoint: transport() === "http" ? endpoint().trim() : undefined,
        command: transport() === "stdio" ? command().trim() : undefined,
        args: transport() === "stdio" ? splitArgs(args()) : undefined,
        bearer: bearer().trim() || undefined,
        allowed_tools: splitNames(allowedTools()),
        approval_policy: approval(),
      });
      servers.update((items) => [created, ...items]);
      name.set("");
      endpoint.set("");
      command.set("");
      args.set("");
      bearer.set("");
      allowedTools.set("");
    } catch (error) {
      message.set(describeError(error));
    } finally {
      busy.set(false);
    }
  };

  const toggleServer = async (server: McpServer): Promise<void> => {
    try {
      const updated = await updateMcpServer(server.id, { enabled: !server.enabled });
      servers.update((items) =>
        items.map((item) => (item.id === server.id ? updated : item)),
      );
    } catch (error) {
      message.set(describeError(error));
    }
  };

  const removeServer = async (server: McpServer): Promise<void> => {
    const result = await AlertDialog.show({
      title: "删除 MCP server？",
      description: server.name,
      actions: [
        { id: "cancel", label: "取消", role: "cancel" },
        { id: "delete", label: "删除", role: "destructive" },
      ],
    });
    if (result.action !== "delete") return;
    try {
      await deleteMcpServer(server.id);
      servers.update((items) => items.filter((item) => item.id !== server.id));
    } catch (error) {
      message.set(describeError(error));
    }
  };

  const importSkill = async (): Promise<void> => {
    const repository = repositoryUrl().trim();
    const body = markdown().trim();
    if (!repository && !body) {
      message.set("请填写 skill 仓库 URL 或 SKILL.md 内容");
      return;
    }
    message.set(null);
    busy.set(true);
    try {
      const imported = await importSkills(
        repository ? { repository_url: repository } : { markdown: body },
      );
      skills.update((items) => [...imported, ...items]);
      repositoryUrl.set("");
      markdown.set("");
    } catch (error) {
      message.set(describeError(error));
    } finally {
      busy.set(false);
    }
  };

  const removeSkill = async (skill: Skill): Promise<void> => {
    const result = await AlertDialog.show({
      title: "删除 Skill？",
      description: skill.name,
      actions: [
        { id: "cancel", label: "取消", role: "cancel" },
        { id: "delete", label: "删除", role: "destructive" },
      ],
    });
    if (result.action !== "delete") return;
    try {
      await deleteSkill(skill.id);
      skills.update((items) => items.filter((item) => item.id !== skill.id));
    } catch (error) {
      message.set(describeError(error));
    }
  };

  const refreshExtensions = (): void => {
    extensions.set(listInstalledExtensions());
  };

  const stageExtensionUpdate = async (): Promise<void> => {
    extensionMessage.set(null);
    try {
      const update = await updateSkillExtension(extensionFeed().trim() || undefined);
      extensionMessage.set(
        update
          ? `已下载 ${update.version} (${update.build})，下次启动生效`
          : "没有可用更新",
      );
      refreshExtensions();
    } catch (error) {
      extensionMessage.set(describeError(error));
    }
  };

  void load();
  refreshExtensions();

  return (
    <Scroll style={{ flex: 1 }} contentStyle={{ padding: 12, gap: 12 }}>
      <If when={message()}>
        {(text) => (
          <View class="rounded-(--radius) border border-destructive/30 bg-destructive/10 px-2 py-1.5">
            <Text testID="integration-error" class="text-xs text-destructive">
              {text()}
            </Text>
          </View>
        )}
      </If>

      <View class="gap-2 rounded-(--radius) border border-border p-3">
        <Text class="text-sm font-medium text-foreground">Skill UI 扩展</Text>
        <Input
          testID="extension-feed-input"
          value={extensionFeed()}
          onChange={({ value }) => extensionFeed.set(value)}
          placeholder="https://api.lanting.example/extensions/manifest.json"
          autoCapitalize="none"
          autoCorrect={false}
          style={fieldStyle}
        />
        <Button
          testID="extension-check"
          onPress={() => {
            void stageExtensionUpdate();
          }}
          class="items-center rounded-(--radius) bg-primary px-3 py-2 active:bg-primary/90"
        >
          <Text class="text-sm text-primary-foreground">检查更新</Text>
        </Button>
        <If when={extensionMessage()}>
          {(text) => (
            <Text testID="extension-message" class="text-xs text-muted-foreground">
              {text()}
            </Text>
          )}
        </If>
        <Each of={extensions()} key={(extension) => extension.id}>
          {(extension) => (
            <View class="flex-row items-center justify-between gap-2 rounded-(--radius) bg-muted/40 px-2 py-1">
              <Text class="flex-1 text-xs text-foreground" style={{ numberOfLines: 1 }}>
                {extension().id} · {extension().version} · {extension().state}
              </Text>
            </View>
          )}
        </Each>
      </View>

      <View class="gap-2 rounded-(--radius) border border-border p-3">
        <Text class="text-sm font-medium text-foreground">MCP Server</Text>
        <Input
          testID="mcp-name-input"
          value={name()}
          onChange={({ value }) => name.set(value)}
          placeholder="名称（如 docs）"
          style={fieldStyle}
        />
        <View class="flex-row items-center gap-1">
          <Button
            testID="mcp-transport-http"
            onPress={() => transport.set("http")}
            class={
              transport() === "http"
                ? "rounded-(--radius) bg-primary/10 px-2 py-1"
                : "rounded-(--radius) px-2 py-1 active:bg-muted"
            }
          >
            <Text class="text-xs text-foreground">Streamable HTTP</Text>
          </Button>
          <Button
            testID="mcp-transport-stdio"
            onPress={() => transport.set("stdio")}
            class={
              transport() === "stdio"
                ? "rounded-(--radius) bg-primary/10 px-2 py-1"
                : "rounded-(--radius) px-2 py-1 active:bg-muted"
            }
          >
            <Text class="text-xs text-foreground">stdio</Text>
          </Button>
        </View>
        <If
          when={transport() === "http"}
          else={
            <View class="gap-2">
              <Input
                testID="mcp-command-input"
                value={command()}
                onChange={({ value }) => command.set(value)}
                placeholder="命令（如 npx）"
                autoCapitalize="none"
                autoCorrect={false}
                style={fieldStyle}
              />
              <Input
                testID="mcp-args-input"
                value={args()}
                onChange={({ value }) => args.set(value)}
                placeholder="参数（空格分隔）"
                autoCapitalize="none"
                autoCorrect={false}
                style={fieldStyle}
              />
            </View>
          }
        >
          <Input
            testID="mcp-endpoint-input"
            value={endpoint()}
            onChange={({ value }) => endpoint.set(value)}
            placeholder="https://mcp.example.invalid/mcp"
            autoCapitalize="none"
            autoCorrect={false}
            style={fieldStyle}
          />
        </If>
        <Input
          testID="mcp-bearer-input"
          value={bearer()}
          onChange={({ value }) => bearer.set(value)}
          placeholder="Bearer token（可选，加密保存）"
          masked
          autoCapitalize="none"
          autoCorrect={false}
          style={fieldStyle}
        />
        <Input
          testID="mcp-tools-input"
          value={allowedTools()}
          onChange={({ value }) => allowedTools.set(value)}
          placeholder="工具白名单（逗号分隔，留空允许全部）"
          autoCapitalize="none"
          autoCorrect={false}
          style={fieldStyle}
        />
        <View class="flex-row items-center gap-1">
          <Each of={["auto", "ask", "deny"] as const} key={(item) => item}>
            {(item) => (
              <Button
                testID={`mcp-approval-${item()}`}
                onPress={() => approval.set(item())}
                class={
                  approval() === item()
                    ? "rounded-(--radius) bg-primary/10 px-2 py-1"
                    : "rounded-(--radius) px-2 py-1 active:bg-muted"
                }
              >
                <Text class="text-xs text-foreground">{item()}</Text>
              </Button>
            )}
          </Each>
        </View>
        <Button
          testID="mcp-create"
          onPress={() => {
            void addServer();
          }}
          disabled={busy()}
          class="items-center rounded-(--radius) bg-primary px-3 py-2 active:bg-primary/90 disabled:opacity-50"
        >
          <Text class="text-sm text-primary-foreground">注册 MCP Server</Text>
        </Button>
      </View>

      <Each of={servers()} key={(server) => server.id}>
        {(server) => (
          <View
            testID={`mcp-row-${server().id}`}
            class="gap-1 rounded-(--radius) border border-border p-2"
          >
            <View class="flex-row items-center gap-2">
              <Text class="flex-1 text-sm text-foreground">{server().name}</Text>
              <Text class="text-xs text-muted-foreground">
                {server().transport} · {server().approval_policy}
              </Text>
            </View>
            <Text class="text-xs text-muted-foreground" style={{ numberOfLines: 1 }}>
              {server().endpoint ?? server().command ?? ""}
              {server().has_bearer ? " · token 已加密" : ""}
            </Text>
            <View class="flex-row items-center gap-1">
              <Button
                testID={`mcp-toggle-${server().id}`}
                onPress={() => {
                  void toggleServer(server());
                }}
                class="rounded-(--radius) px-2 py-1 active:bg-muted"
              >
                <Text class="text-xs text-primary">
                  {server().enabled ? "停用" : "启用"}
                </Text>
              </Button>
              <Button
                testID={`mcp-delete-${server().id}`}
                onPress={() => {
                  void removeServer(server());
                }}
                class="rounded-(--radius) px-2 py-1 active:bg-muted"
              >
                <Text class="text-xs text-destructive">删除</Text>
              </Button>
            </View>
          </View>
        )}
      </Each>

      <View class="gap-2 rounded-(--radius) border border-border p-3">
        <Text class="text-sm font-medium text-foreground">Skill 仓库</Text>
        <Input
          testID="skill-repository-input"
          value={repositoryUrl()}
          onChange={({ value }) => repositoryUrl.set(value)}
          placeholder="https://github.com/org/skills.git"
          autoCapitalize="none"
          autoCorrect={false}
          style={fieldStyle}
        />
        <Input
          testID="skill-markdown-input"
          value={markdown()}
          onChange={({ value }) => markdown.set(value)}
          placeholder="或粘贴单个 SKILL.md"
          multiline
          style={{ ...fieldStyle, minHeight: 88 }}
        />
        <Button
          testID="skill-import"
          onPress={() => {
            void importSkill();
          }}
          disabled={busy()}
          class="items-center rounded-(--radius) bg-primary px-3 py-2 active:bg-primary/90 disabled:opacity-50"
        >
          <Text class="text-sm text-primary-foreground">导入 Skill</Text>
        </Button>
      </View>

      <Each of={skills()} key={(skill) => skill.id}>
        {(skill) => (
          <View
            testID={`skill-row-${skill().id}`}
            class="flex-row items-center gap-2 rounded-(--radius) border border-border p-2"
          >
            <View class="flex-1">
              <Text class="text-sm text-foreground">
                {skill().name}
                {skill().version ? ` · ${skill().version}` : ""}
              </Text>
              <Text class="text-xs text-muted-foreground" style={{ numberOfLines: 2 }}>
                {skill().description}
              </Text>
              <If when={skill().ui_package}>
                {(ui) => <Text class="text-xs text-primary">UI: {ui()}</Text>}
              </If>
            </View>
            <Button
              testID={`skill-delete-${skill().id}`}
              onPress={() => {
                void removeSkill(skill());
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
