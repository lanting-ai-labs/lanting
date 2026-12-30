import { openUrl, Scroll, signal, Text, token, View } from "nsh";
import { AlertDialog, Button, Checkbox, Dialog, Input } from "nsh/base";

import {
  connectGitHub,
  createAgentHook,
  createMcpServer,
  deleteAgentHook,
  deleteMcpServer,
  deleteSkill,
  disconnectGitHub,
  disconnectMcpOAuth,
  disconnectMcpOAuthAccount,
  getGitHubConnection,
  importSkills,
  listAgentHooks,
  listMcpServers,
  listSkills,
  setDefaultMcpOAuthAccount,
  startMcpOAuth,
  updateAgentHook,
  updateMcpServer,
  updateSkill,
} from "../api";
import type {
  AgentHook,
  AgentHookEvent,
  AgentHookHandlerType,
  GitHubConnection,
  McpServer,
  Skill,
} from "../api";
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
  borderColor: token("input"),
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

const HOOK_EVENTS: AgentHookEvent[] = [
  "SessionStart",
  "UserPromptSubmit",
  "PreToolUse",
  "PostToolUse",
  "Stop",
];

export function ExtensionConfigPanel() {
  const servers = signal<McpServer[]>([]);
  const skills = signal<Skill[]>([]);
  const editingSkillId = signal<string | null>(null);
  const skillName = signal("");
  const skillDescription = signal("");
  const skillVersion = signal("");
  const skillBody = signal("");
  const skillEnabled = signal(true);
  const name = signal("");
  const transport = signal<"http" | "stdio">("http");
  const endpoint = signal("");
  const command = signal("");
  const args = signal("");
  const bearer = signal("");
  const oauthEnabled = signal(false);
  const oauthClientId = signal("");
  const allowedTools = signal("");
  const approval = signal<"auto" | "ask" | "deny">("ask");
  const repositoryUrl = signal("");
  const markdown = signal("");
  const message = signal<string | null>(null);
  const oauthMessage = signal<string | null>(null);
  const oauthDialogServer = signal<McpServer | null>(null);
  const oauthAccountLabel = signal("");
  const oauthAccountHint = signal("");
  const busy = signal(false);
  const extensions = signal<Array<ExtensionInfo & { installed: boolean }>>([]);
  const extensionFeed = signal("");
  const extensionMessage = signal<string | null>(null);
  const githubConnection = signal<GitHubConnection>({ connected: false });
  const githubToken = signal("");
  const githubMessage = signal<string | null>(null);
  const agentHooks = signal<AgentHook[]>([]);
  const hookName = signal("");
  const hookEvent = signal<AgentHookEvent>("PreToolUse");
  const hookMatcher = signal("");
  const hookHandlerType = signal<AgentHookHandlerType>("mcp_tool");
  const hookServer = signal("");
  const hookTool = signal("");
  const hookCommand = signal("");
  const hookInput = signal('{"command":"${tool_input.command}"}');
  const hookTimeout = signal("30");
  const hookMessage = signal<string | null>(null);

  const load = async (): Promise<void> => {
    void loadGitHub();
    void loadHooks();
    try {
      const [serverList, skillList] = await Promise.all([listMcpServers(), listSkills()]);
      servers.set(serverList);
      skills.set(skillList);
    } catch (error) {
      message.set(describeError(error));
    }
  };

  const loadHooks = async (): Promise<void> => {
    try {
      agentHooks.set(await listAgentHooks());
    } catch {
      agentHooks.set([]);
    }
  };

  const loadGitHub = async (): Promise<void> => {
    try {
      githubConnection.set(await getGitHubConnection());
    } catch {
      githubConnection.set({ connected: false });
    }
  };

  const saveGitHub = async (): Promise<void> => {
    const token = githubToken().trim();
    if (!token) {
      githubMessage.set("请填写 GitHub Token");
      return;
    }
    githubMessage.set(null);
    busy.set(true);
    try {
      const connection = await connectGitHub(token);
      githubConnection.set(connection);
      githubToken.set("");
      githubMessage.set(`已连接 @${connection.login ?? "github"}`);
    } catch (error) {
      githubMessage.set(describeError(error));
    } finally {
      busy.set(false);
    }
  };

  const removeGitHub = async (): Promise<void> => {
    const result = await AlertDialog.show({
      closeOnBackdropPress: true,
      title: "断开 GitHub？",
      description: githubConnection().login ?? "",
      actions: [
        { id: "cancel", label: "取消", role: "cancel" },
        { id: "delete", label: "断开", role: "destructive" },
      ],
    });
    if (result.action !== "delete") return;
    githubMessage.set(null);
    busy.set(true);
    try {
      githubConnection.set(await disconnectGitHub());
      githubMessage.set("已断开 GitHub");
    } catch (error) {
      githubMessage.set(describeError(error));
    } finally {
      busy.set(false);
    }
  };

  const addHook = async (): Promise<void> => {
    const name = hookName().trim();
    const handlerType = hookHandlerType();
    const server = hookServer().trim();
    const tool = hookTool().trim();
    const command = hookCommand().trim();
    const timeout = Number(hookTimeout());
    if (!name) {
      hookMessage.set("请填写 Hook 名称");
      return;
    }
    if (handlerType === "mcp_tool" && (!server || !tool)) {
      hookMessage.set("请填写 MCP Server 和工具名");
      return;
    }
    if (handlerType === "command" && !command) {
      hookMessage.set("请填写命令");
      return;
    }
    let inputTemplate: Record<string, unknown>;
    try {
      const parsed = JSON.parse(hookInput().trim() || "{}") as unknown;
      if (!parsed || Array.isArray(parsed) || typeof parsed !== "object") {
        throw new Error("not an object");
      }
      inputTemplate = parsed as Record<string, unknown>;
    } catch {
      hookMessage.set("参数模板必须是 JSON 对象");
      return;
    }
    if (!Number.isInteger(timeout) || timeout < 1 || timeout > 600) {
      hookMessage.set("超时必须是 1–600 秒");
      return;
    }
    hookMessage.set(null);
    busy.set(true);
    try {
      const created = await createAgentHook({
        name,
        event: hookEvent(),
        matcher: hookMatcher().trim() || undefined,
        handler_type: handlerType,
        server_name: handlerType === "mcp_tool" ? server : undefined,
        tool_name: handlerType === "mcp_tool" ? tool : undefined,
        command: handlerType === "command" ? command : undefined,
        input_template: handlerType === "mcp_tool" ? inputTemplate : undefined,
        timeout_secs: timeout,
        enabled: true,
      });
      agentHooks.update((items) => [...items, created]);
      hookName.set("");
      hookMatcher.set("");
      hookServer.set("");
      hookTool.set("");
      hookCommand.set("");
      hookMessage.set("已创建 Hook");
    } catch (error) {
      hookMessage.set(describeError(error));
    } finally {
      busy.set(false);
    }
  };

  const toggleHook = async (hook: AgentHook): Promise<void> => {
    hookMessage.set(null);
    try {
      const updated = await updateAgentHook(hook.id, {
        name: hook.name,
        event: hook.event,
        matcher: hook.matcher,
        handler_type: hook.handler_type,
        server_name: hook.server_name ?? undefined,
        tool_name: hook.tool_name ?? undefined,
        command: hook.command ?? undefined,
        input_template: hook.input_template,
        timeout_secs: hook.timeout_secs,
        enabled: !hook.enabled,
      });
      agentHooks.update((items) =>
        items.map((item) => (item.id === hook.id ? updated : item)),
      );
    } catch (error) {
      hookMessage.set(describeError(error));
    }
  };

  const removeHook = async (hook: AgentHook): Promise<void> => {
    const result = await AlertDialog.show({
      closeOnBackdropPress: true,
      title: "删除 Hook？",
      description: hook.name,
      actions: [
        { id: "cancel", label: "取消", role: "cancel" },
        { id: "delete", label: "删除", role: "destructive" },
      ],
    });
    if (result.action !== "delete") return;
    hookMessage.set(null);
    try {
      await deleteAgentHook(hook.id);
      agentHooks.update((items) => items.filter((item) => item.id !== hook.id));
    } catch (error) {
      hookMessage.set(describeError(error));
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
        oauth_enabled: transport() === "http" && oauthEnabled(),
        oauth_client_id:
          transport() === "http" && oauthEnabled() ? oauthClientId().trim() || undefined : undefined,
        allowed_tools: splitNames(allowedTools()),
        approval_policy: approval(),
      });
      servers.update((items) => [created, ...items]);
      name.set("");
      endpoint.set("");
      command.set("");
      args.set("");
      bearer.set("");
      oauthEnabled.set(false);
      oauthClientId.set("");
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
      closeOnBackdropPress: true,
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

  const connectOAuth = async (
    server: McpServer,
    label?: string,
    accountHint?: string,
  ): Promise<void> => {
    message.set(null);
    oauthMessage.set(null);
    busy.set(true);
    try {
      const start = await startMcpOAuth(server.id, {
        label: label?.trim() || undefined,
        account_hint: accountHint?.trim() || undefined,
      });
      await openUrl(start.authorization_url);
      oauthMessage.set("请在浏览器完成账号授权，然后点击“刷新”");
    } catch (error) {
      message.set(describeError(error));
    } finally {
      busy.set(false);
    }
  };

  const requestConnectOAuth = (server: McpServer): void => {
    if ((server.oauth_connections?.length ?? 0) === 0) {
      void connectOAuth(server);
      return;
    }
    oauthDialogServer.set(server);
    oauthAccountLabel.set("");
    oauthAccountHint.set("");
  };

  const submitOAuthAccount = async (): Promise<void> => {
    const server = oauthDialogServer();
    if (!server) return;
    const label = oauthAccountLabel().trim();
    if (!label) {
      oauthMessage.set("请填写账号标签");
      return;
    }
    oauthDialogServer.set(null);
    await connectOAuth(server, label, oauthAccountHint());
  };

  const disconnectOAuth = async (
    server: McpServer,
    connectionId?: string,
  ): Promise<void> => {
    message.set(null);
    oauthMessage.set(null);
    try {
      const updated =
        connectionId && (server.oauth_connections?.length ?? 0) > 1
          ? await disconnectMcpOAuthAccount(server.id, connectionId)
          : await disconnectMcpOAuth(server.id);
      servers.update((items) =>
        items.map((item) => (item.id === server.id ? updated : item)),
      );
      oauthMessage.set(connectionId ? "已断开该账号的 OAuth" : "已断开全部 OAuth 账号");
    } catch (error) {
      message.set(describeError(error));
    }
  };

  const makeDefaultOAuth = async (
    server: McpServer,
    connectionId: string,
  ): Promise<void> => {
    message.set(null);
    oauthMessage.set(null);
    try {
      const updated = await setDefaultMcpOAuthAccount(server.id, connectionId);
      servers.update((items) =>
        items.map((item) => (item.id === server.id ? updated : item)),
      );
      oauthMessage.set("已更新默认账号");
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
      closeOnBackdropPress: true,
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

  const startEditSkill = (skill: Skill): void => {
    editingSkillId.set(skill.id);
    skillName.set(skill.name);
    skillDescription.set(skill.description);
    skillVersion.set(skill.version);
    skillBody.set(skill.body);
    skillEnabled.set(skill.enabled);
    message.set(null);
  };

  const cancelEditSkill = (): void => {
    editingSkillId.set(null);
    skillName.set("");
    skillDescription.set("");
    skillVersion.set("");
    skillBody.set("");
    skillEnabled.set(true);
  };

  const saveSkill = async (): Promise<void> => {
    const id = editingSkillId();
    if (!id) return;
    const name = skillName().trim();
    const body = skillBody().trim();
    if (!name) {
      message.set("请填写 Skill 名称");
      return;
    }
    if (!body) {
      message.set("请填写 Skill 指令");
      return;
    }
    message.set(null);
    busy.set(true);
    try {
      const updated = await updateSkill(id, {
        name,
        description: skillDescription().trim(),
        version: skillVersion().trim(),
        body,
        enabled: skillEnabled(),
      });
      skills.update((items) =>
        items.map((item) => (item.id === id ? updated : item)),
      );
      cancelEditSkill();
    } catch (error) {
      message.set(describeError(error));
    } finally {
      busy.set(false);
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
    <Scroll style={{ flex: 1 }} contentStyle={{ padding: 20, gap: 16 }}>
      <If when={message()}>
        {(text) => (
          <View class="rounded-(--radius) border border-destructive/30 bg-destructive/10 px-2 py-1.5">
            <Text testID="integration-error" class="text-xs text-destructive">
              {text()}
            </Text>
          </View>
        )}
      </If>
      <If when={oauthMessage()}>
        {(text) => (
          <Text testID="mcp-oauth-message" class="text-xs text-muted-foreground">
            {text()}
          </Text>
        )}
      </If>

      <If when={false}>
      <View class="gap-2 rounded-(--radius) border border-border p-3">
        <View class="flex-row items-center justify-between">
          <Text class="text-sm font-medium text-foreground">GitHub</Text>
          <Button
            testID="github-refresh"
            onPress={() => {
              void loadGitHub();
            }}
            class="rounded-(--radius) border border-border px-2 py-1 active:bg-muted"
          >
            <Text class="text-xs text-foreground">刷新</Text>
          </Button>
        </View>
        <If
          when={githubConnection().connected}
          else={
            <View class="gap-2">
              <Input
                testID="github-token-input"
                value={githubToken()}
                onChange={({ value }) => githubToken.set(value)}
                placeholder="GitHub Personal Access Token"
                masked
                autoCapitalize="none"
                autoCorrect={false}
                style={fieldStyle}
              />
              <Button
                testID="github-connect"
                disabled={busy() || !githubToken().trim()}
                onPress={() => {
                  void saveGitHub();
                }}
                class="items-center rounded-(--radius) bg-primary px-3 py-2 active:bg-primary/90 disabled:opacity-50"
              >
                <Text class="text-sm text-primary-foreground">连接 GitHub</Text>
              </Button>
            </View>
          }
        >
          <View class="flex-row items-center justify-between gap-2 rounded-(--radius) bg-muted/40 px-2 py-1.5">
            <View class="flex-1">
              <Text testID="github-connected-account" class="text-xs text-foreground">
                @{githubConnection().login}
              </Text>
              <If when={Boolean(githubConnection().display_name)}>
                <Text class="text-[11px] text-muted-foreground">
                  {githubConnection().display_name}
                </Text>
              </If>
            </View>
            <Button
              testID="github-disconnect"
              disabled={busy()}
              onPress={() => {
                void removeGitHub();
              }}
              class="rounded-(--radius) px-2 py-1 active:bg-muted disabled:opacity-50"
            >
              <Text class="text-xs text-destructive">断开</Text>
            </Button>
          </View>
        </If>
        <If when={githubMessage()}>
          {(text) => (
            <Text testID="github-message" class="text-xs text-muted-foreground">
              {text()}
            </Text>
          )}
        </If>
      </View>
      </If>

      <View class="gap-2 rounded-(--radius) border border-border p-3">
        <View class="flex-row items-center justify-between">
          <Text class="text-sm font-medium text-foreground">Agent Hooks</Text>
          <Button
            testID="hooks-refresh"
            onPress={() => {
              void loadHooks();
            }}
            class="rounded-(--radius) border border-border px-2 py-1 active:bg-muted"
          >
            <Text class="text-xs text-foreground">刷新</Text>
          </Button>
        </View>
        <Input
          testID="hook-name-input"
          value={hookName()}
          onChange={({ value }) => hookName.set(value)}
          placeholder="Hook 名称"
          style={fieldStyle}
        />
        <View class="flex-row flex-wrap gap-1">
          <Each of={HOOK_EVENTS} key={(event) => event}>
            {(event) => (
              <Button
                testID={`hook-event-${event()}`}
                onPress={() => hookEvent.set(event())}
                class={
                  hookEvent() === event()
                    ? "rounded-(--radius) bg-primary/10 px-2 py-1"
                    : "rounded-(--radius) px-2 py-1 active:bg-muted"
                }
              >
                <Text class="text-[11px] text-foreground">{event()}</Text>
              </Button>
            )}
          </Each>
        </View>
        <Input
          testID="hook-matcher-input"
          value={hookMatcher()}
          onChange={({ value }) => hookMatcher.set(value)}
          placeholder="Matcher 正则（可选，如 ^Bash$）"
          autoCapitalize="none"
          autoCorrect={false}
          style={fieldStyle}
        />
        <View class="flex-row gap-1">
          <Button
            testID="hook-handler-mcp_tool"
            onPress={() => hookHandlerType.set("mcp_tool")}
            class={
              hookHandlerType() === "mcp_tool"
                ? "rounded-(--radius) bg-primary/10 px-2 py-1"
                : "rounded-(--radius) px-2 py-1 active:bg-muted"
            }
          >
            <Text class="text-xs text-foreground">MCP Tool</Text>
          </Button>
          <Button
            testID="hook-handler-command"
            onPress={() => hookHandlerType.set("command")}
            class={
              hookHandlerType() === "command"
                ? "rounded-(--radius) bg-primary/10 px-2 py-1"
                : "rounded-(--radius) px-2 py-1 active:bg-muted"
            }
          >
            <Text class="text-xs text-foreground">Command</Text>
          </Button>
        </View>
        <If
          when={hookHandlerType() === "mcp_tool"}
          else={
            <Input
              testID="hook-command-input"
              value={hookCommand()}
              onChange={({ value }) => hookCommand.set(value)}
              placeholder="Shell 命令"
              autoCapitalize="none"
              autoCorrect={false}
              style={fieldStyle}
            />
          }
        >
          <View class="gap-2">
            <View class="flex-row gap-2">
              <Input
                testID="hook-server-input"
                value={hookServer()}
                onChange={({ value }) => hookServer.set(value)}
                placeholder="MCP Server"
                autoCapitalize="none"
                autoCorrect={false}
                style={{ ...fieldStyle, flex: 1 }}
              />
              <Input
                testID="hook-tool-input"
                value={hookTool()}
                onChange={({ value }) => hookTool.set(value)}
                placeholder="工具名"
                autoCapitalize="none"
                autoCorrect={false}
                style={{ ...fieldStyle, flex: 1 }}
              />
            </View>
            <Input
              testID="hook-input-template"
              value={hookInput()}
              onChange={({ value }) => hookInput.set(value)}
              placeholder={'{"command":"${tool_input.command}"}'}
              autoCapitalize="none"
              autoCorrect={false}
              style={fieldStyle}
            />
          </View>
        </If>
        <View class="flex-row items-center gap-2">
          <Input
            testID="hook-timeout-input"
            value={hookTimeout()}
            onChange={({ value }) => hookTimeout.set(value)}
            placeholder="超时秒数"
            style={{ ...fieldStyle, width: 120 }}
          />
          <Button
            testID="hook-create"
            disabled={busy()}
            onPress={() => {
              void addHook();
            }}
            class="flex-1 items-center rounded-(--radius) bg-primary px-3 py-2 active:bg-primary/90 disabled:opacity-50"
          >
            <Text class="text-sm text-primary-foreground">创建 Hook</Text>
          </Button>
        </View>
        <If when={hookMessage()}>
          {(text) => (
            <Text testID="hook-message" class="text-xs text-muted-foreground">
              {text()}
            </Text>
          )}
        </If>
        <If when={agentHooks().length === 0}>
          <Text class="text-xs text-muted-foreground">暂无 Hook</Text>
        </If>
        <Each of={agentHooks()} key={(hook) => hook.id}>
          {(hook) => (
            <View
              testID={`hook-row-${hook().id}`}
              class="flex-row items-center justify-between gap-2 rounded-(--radius) bg-muted/40 px-2 py-1.5"
            >
              <View class="flex-1">
                <Text class="text-xs text-foreground">
                  {hook().name} · {hook().event}
                </Text>
                <Text
                  class="text-[11px] text-muted-foreground"
                  style={{ numberOfLines: 1 }}
                >
                  {hook().handler_type === "command"
                    ? `command · ${hook().command ?? ""}`
                    : `mcp_tool · ${hook().server_name ?? ""}/${hook().tool_name ?? ""}`}
                  {hook().matcher ? ` · ${hook().matcher}` : ""}
                </Text>
              </View>
              <Button
                testID={`hook-toggle-${hook().id}`}
                disabled={busy()}
                onPress={() => {
                  void toggleHook(hook());
                }}
                class="rounded-(--radius) px-2 py-1 active:bg-muted disabled:opacity-50"
              >
                <Text class="text-[11px] text-primary">
                  {hook().enabled ? "停用" : "启用"}
                </Text>
              </Button>
              <Button
                testID={`hook-delete-${hook().id}`}
                disabled={busy()}
                onPress={() => {
                  void removeHook(hook());
                }}
                class="rounded-(--radius) px-2 py-1 active:bg-muted disabled:opacity-50"
              >
                <Text class="text-[11px] text-destructive">删除</Text>
              </Button>
            </View>
          )}
        </Each>
      </View>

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

      <If when={false}>
      <View class="gap-2 rounded-(--radius) border border-border p-3">
        <View class="flex-row items-center justify-between">
          <Text class="text-sm font-medium text-foreground">MCP Server</Text>
          <Button
            testID="mcp-refresh"
            onPress={() => {
              void load();
            }}
            class="rounded-(--radius) border border-border px-2 py-1 active:bg-muted"
          >
            <Text class="text-xs text-foreground">刷新</Text>
          </Button>
        </View>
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
        <If when={transport() === "http"}>
          <View class="gap-1">
            <Checkbox
              testID="mcp-oauth-enabled"
              checked={oauthEnabled()}
              onChange={({ checked }) => oauthEnabled.set(checked)}
              class="flex-row items-center gap-2 py-1"
              indicatorClass="h-4 w-4 items-center justify-center rounded border border-input checked:border-primary checked:bg-primary"
              indicator={<Text class="text-xs text-primary-foreground">✓</Text>}
            >
              <Text class="text-sm text-foreground">使用 OAuth 授权</Text>
            </Checkbox>
            <If when={oauthEnabled()}>
              <Input
                testID="mcp-oauth-client-id"
                value={oauthClientId()}
                onChange={({ value }) => oauthClientId.set(value)}
                placeholder="OAuth Client ID（可选，留空自动注册）"
                autoCapitalize="none"
                autoCorrect={false}
                style={fieldStyle}
              />
            </If>
          </View>
        </If>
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
              {server().oauth_enabled
                ? ` · OAuth · ${server().oauth_connections?.length ?? 0} 个账号`
                : ""}
            </Text>
            <If when={(server().oauth_connections?.length ?? 0) > 0}>
              <View class="gap-1">
                <Each
                  of={server().oauth_connections ?? []}
                  key={(connection) => connection.id}
                >
                  {(connection) => (
                    <View
                      testID={`mcp-oauth-account-${server().id}-${connection().id}`}
                      class="flex-row items-center gap-2 rounded-(--radius) bg-muted/40 px-2 py-1"
                    >
                      <View class="flex-1">
                        <Text class="text-xs text-foreground">
                          {connection().label}
                          {connection().is_default ? " · 默认" : ""}
                        </Text>
                        <If when={Boolean(connection().account_hint)}>
                          <Text
                            class="text-[11px] text-muted-foreground"
                            style={{ numberOfLines: 1 }}
                          >
                            {connection().account_hint}
                          </Text>
                        </If>
                      </View>
                      <If when={!connection().is_default}>
                        <Button
                          testID={`mcp-oauth-default-${server().id}-${connection().id}`}
                          disabled={busy()}
                          onPress={() => {
                            void makeDefaultOAuth(server(), connection().id);
                          }}
                          class="rounded-(--radius) px-1.5 py-0.5 active:bg-muted disabled:opacity-50"
                        >
                          <Text class="text-[11px] text-primary">设为默认</Text>
                        </Button>
                      </If>
                      <Button
                        testID={
                          (server().oauth_connections?.length ?? 0) === 1
                            ? `mcp-oauth-disconnect-${server().id}`
                            : `mcp-oauth-disconnect-${server().id}-${connection().id}`
                        }
                        disabled={busy()}
                        onPress={() => {
                          void disconnectOAuth(server(), connection().id);
                        }}
                        class="rounded-(--radius) px-1.5 py-0.5 active:bg-muted disabled:opacity-50"
                      >
                        <Text class="text-[11px] text-destructive">断开</Text>
                      </Button>
                    </View>
                  )}
                </Each>
              </View>
            </If>
            <View class="flex-row items-center gap-1">
              <If when={server().oauth_enabled}>
                <If
                  when={(server().oauth_connections?.length ?? 0) === 0}
                  else={
                    <Button
                      testID={`mcp-oauth-add-${server().id}`}
                      disabled={busy()}
                      onPress={() => requestConnectOAuth(server())}
                      class="rounded-(--radius) px-2 py-1 active:bg-muted disabled:opacity-50"
                    >
                      <Text class="text-xs text-primary">添加账号</Text>
                    </Button>
                  }
                >
                  <Button
                    testID={`mcp-oauth-connect-${server().id}`}
                    disabled={busy()}
                    onPress={() => requestConnectOAuth(server())}
                    class="rounded-(--radius) px-2 py-1 active:bg-muted disabled:opacity-50"
                  >
                    <Text class="text-xs text-primary">连接账号</Text>
                  </Button>
                </If>
              </If>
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

      <If when={editingSkillId() !== null}>
        <View
          testID="skill-editor"
          class="gap-2 rounded-(--radius) border border-primary/30 bg-primary/5 p-3"
        >
          <Text class="text-sm font-medium text-foreground">编辑 Skill</Text>
          <Input
            testID="skill-edit-name"
            value={skillName()}
            onChange={({ value }) => skillName.set(value)}
            placeholder="Skill 名称"
            style={fieldStyle}
          />
          <Input
            testID="skill-edit-description"
            value={skillDescription()}
            onChange={({ value }) => skillDescription.set(value)}
            placeholder="描述"
            style={fieldStyle}
          />
          <Input
            testID="skill-edit-version"
            value={skillVersion()}
            onChange={({ value }) => skillVersion.set(value)}
            placeholder="版本"
            style={fieldStyle}
          />
          <Input
            testID="skill-edit-body"
            value={skillBody()}
            onChange={({ value }) => skillBody.set(value)}
            placeholder="Skill 指令正文"
            multiline
            style={{ ...fieldStyle, minHeight: 120 }}
          />
          <Checkbox
            testID="skill-edit-enabled"
            checked={skillEnabled()}
            onChange={({ checked }) => skillEnabled.set(checked)}
            class="flex-row items-center gap-2 py-1"
            indicatorClass="h-4 w-4 items-center justify-center rounded border border-input checked:border-primary checked:bg-primary"
            indicator={<Text class="text-xs text-primary-foreground">✓</Text>}
          >
            <Text class="text-sm text-foreground">启用此 Skill</Text>
          </Checkbox>
          <View class="flex-row items-center gap-2">
            <Button
              testID="skill-edit-save"
              disabled={busy()}
              onPress={() => {
                void saveSkill();
              }}
              class="items-center rounded-(--radius) bg-primary px-3 py-2 active:bg-primary/90 disabled:opacity-50"
            >
              <Text class="text-sm text-primary-foreground">保存</Text>
            </Button>
            <Button
              testID="skill-edit-cancel"
              disabled={busy()}
              onPress={cancelEditSkill}
              class="items-center rounded-(--radius) border border-border px-3 py-2 active:bg-muted disabled:opacity-50"
            >
              <Text class="text-sm text-foreground">取消</Text>
            </Button>
          </View>
        </View>
      </If>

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
                {skill().enabled ? "" : "（已停用）"}
              </Text>
              <Text class="text-xs text-muted-foreground" style={{ numberOfLines: 2 }}>
                {skill().description}
              </Text>
              <If when={skill().ui_package}>
                {(ui) => <Text class="text-xs text-primary">UI: {ui()}</Text>}
              </If>
            </View>
            <Button
              testID={`skill-edit-${skill().id}`}
              onPress={() => startEditSkill(skill())}
              class="rounded-(--radius) px-2 py-1 active:bg-muted"
            >
              <Text class="text-xs text-primary">编辑</Text>
            </Button>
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
      </If>

      <If when={oauthDialogServer()}>
        {(server) => (
          <Dialog closeOnBackdropPress={true}
            testID="mcp-oauth-account-dialog"
            open={true}
            onOpenChange={({ open }) => {
              if (!open) oauthDialogServer.set(null);
            }}
            animation="fade"
            backdropClass="bg-black/30"
            accessibilityLabel="添加 MCP 账号"
            class="m-auto w-[460px] gap-3 rounded-(--radius) bg-background p-4"
          >
            <Text class="text-base font-semibold text-foreground">
              添加账号 · {server().name}
            </Text>
            <Input
              testID="mcp-oauth-account-label"
              value={oauthAccountLabel()}
              onChange={({ value }) => oauthAccountLabel.set(value)}
              placeholder="账号标签（如 工作、个人）"
              style={fieldStyle}
            />
            <Input
              testID="mcp-oauth-account-hint"
              value={oauthAccountHint()}
              onChange={({ value }) => oauthAccountHint.set(value)}
              placeholder="账号提示（可选，如工作邮箱域名）"
              style={fieldStyle}
            />
            <View class="flex-row items-center justify-end gap-2">
              <Button
                testID="mcp-oauth-account-cancel"
                onPress={() => oauthDialogServer.set(null)}
                class="rounded-(--radius) border border-border px-3 py-1.5 active:bg-muted"
              >
                <Text class="text-sm text-foreground">取消</Text>
              </Button>
              <Button
                testID="mcp-oauth-account-save"
                disabled={busy() || !oauthAccountLabel().trim()}
                onPress={() => {
                  void submitOAuthAccount();
                }}
                class="rounded-(--radius) bg-primary px-3 py-1.5 active:bg-primary/90 disabled:opacity-50"
              >
                <Text class="text-sm text-primary-foreground">继续授权</Text>
              </Button>
            </View>
          </Dialog>
        )}
      </If>
    </Scroll>
  );
}
