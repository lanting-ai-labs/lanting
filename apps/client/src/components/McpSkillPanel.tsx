import { Image, openUrl, Picker, Scroll, signal, Text, token, View } from "nsh";
import { AlertDialog, Button, Checkbox, Dialog, Input } from "nsh/base";

import {
  createMcpServer,
  deleteMcpServer,
  deleteSkill,
  disconnectMcpOAuth,
  disconnectMcpOAuthAccount,
  importSkills,
  listMcpServers,
  listSkillFiles,
  listSkills,
  setDefaultMcpOAuthAccount,
  startMcpOAuth,
  updateMcpServer,
  updateSkill,
  getSkillFile,
} from "../api";
import type { McpServer, Skill, SkillFile, SkillFileContent } from "../api";
import { describeError } from "../format";

const fieldStyle = {
  paddingHorizontal: 10,
  paddingVertical: 9,
  borderWidth: 1,
  borderColor: token("input"),
  borderRadius: 8,
};

type Section = "mcp" | "skill";

interface McpJsonInput {
  name: string;
  transport: "http" | "stdio";
  endpoint?: string;
  command?: string;
  args?: string[];
  bearer?: string;
  oauth_enabled?: boolean;
  oauth_client_id?: string;
  allowed_tools?: string[];
  approval_policy?: "auto" | "ask" | "deny";
  enabled?: boolean;
}

function bearerFromHeaders(headers: unknown): string | undefined {
  if (!headers || typeof headers !== "object" || Array.isArray(headers)) return undefined;
  const record = headers as Record<string, unknown>;
  const value =
    record.Authorization ??
    record.authorization;
  if (typeof value !== "string") return undefined;
  return value.replace(/^Bearer\s+/i, "").trim() || undefined;
}

function parseMcpJson(raw: string): McpJsonInput[] {
  const parsed = JSON.parse(raw) as unknown;
  if (!parsed || typeof parsed !== "object" || Array.isArray(parsed)) {
    throw new Error("MCP JSON 必须是对象");
  }
  const root = parsed as Record<string, unknown>;
  const container =
    root.mcpServers && typeof root.mcpServers === "object" && !Array.isArray(root.mcpServers)
      ? (root.mcpServers as Record<string, unknown>)
      : typeof root.name === "string"
        ? { [root.name]: root }
        : root;
  const entries = Object.entries(container);
  if (entries.length === 0) throw new Error("MCP JSON 中没有服务配置");
  return entries.map(([fallbackName, value]) => {
    if (!value || typeof value !== "object" || Array.isArray(value)) {
      throw new Error(`${fallbackName} 的配置必须是对象`);
    }
    const item = value as Record<string, unknown>;
    const name = typeof item.name === "string" && item.name.trim() ? item.name.trim() : fallbackName;
    const command = typeof item.command === "string" ? item.command.trim() : "";
    const endpoint = [item.url, item.endpoint, item.serverUrl].find(
      (candidate): candidate is string => typeof candidate === "string" && candidate.trim().length > 0,
    )?.trim();
    const requestedTransport = item.transport ?? item.type;
    const transport: "http" | "stdio" =
      command || requestedTransport === "stdio" ? "stdio" : "http";
    if (transport === "stdio" && !command) throw new Error(`${name} 缺少 command`);
    if (transport === "http" && !endpoint) throw new Error(`${name} 缺少 url 或 endpoint`);
    const args = Array.isArray(item.args)
      ? item.args.filter((arg): arg is string => typeof arg === "string")
      : undefined;
    const toolsSource = item.allowed_tools ?? item.allowedTools ?? item.tools;
    const allowed_tools = Array.isArray(toolsSource)
      ? toolsSource.filter((tool): tool is string => typeof tool === "string")
      : undefined;
    const oauth =
      item.oauth && typeof item.oauth === "object" && !Array.isArray(item.oauth)
        ? (item.oauth as Record<string, unknown>)
        : {};
    const oauthEnabled =
      item.oauth_enabled === true ||
      item.oauthEnabled === true ||
      Boolean(item.oauth && typeof item.oauth === "object");
    const approvalRaw = item.approval_policy ?? item.approvalPolicy;
    const approval =
      approvalRaw === "auto" || approvalRaw === "ask" || approvalRaw === "deny"
        ? approvalRaw
        : undefined;
    return {
      name,
      transport,
      endpoint: transport === "http" ? endpoint : undefined,
      command: transport === "stdio" ? command : undefined,
      args: transport === "stdio" ? args : undefined,
      bearer:
        (typeof item.bearer === "string" ? item.bearer.trim() : "") ||
        (typeof item.token === "string" ? item.token.trim() : "") ||
        bearerFromHeaders(item.headers),
      oauth_enabled: transport === "http" ? oauthEnabled : undefined,
      oauth_client_id:
        typeof oauth.client_id === "string"
          ? oauth.client_id
          : typeof item.oauth_client_id === "string"
            ? item.oauth_client_id
            : undefined,
      allowed_tools,
      approval_policy: approval,
      enabled: item.enabled !== false,
    };
  });
}

function bytesToBase64(bytes: Uint8Array): string {
  let binary = "";
  const chunk = 0x8000;
  for (let offset = 0; offset < bytes.length; offset += chunk) {
    binary += String.fromCharCode(...bytes.subarray(offset, offset + chunk));
  }
  return btoa(binary);
}

export function McpSkillPanel() {
  const section = signal<Section>("mcp");
  const servers = signal<McpServer[]>([]);
  const skills = signal<Skill[]>([]);
  const message = signal<string | null>(null);
  const busy = signal(false);
  const mcpOpen = signal(false);
  const skillOpen = signal(false);
  const oauthDialogServer = signal<McpServer | null>(null);
  const oauthAccountLabel = signal("");
  const oauthAccountHint = signal("");
  const mcpJson = signal("");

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
  const zipBase64 = signal("");
  const zipName = signal("");

  const editingSkillId = signal<string | null>(null);
  const skillName = signal("");
  const skillDescription = signal("");
  const skillVersion = signal("");
  const skillBody = signal("");
  const skillEnabled = signal(true);
  const skillFiles = signal<SkillFile[]>([]);
  const selectedSkillPath = signal("");
  const selectedSkillFile = signal<SkillFileContent | null>(null);
  const skillFilesError = signal<string | null>(null);

  const load = async (): Promise<void> => {
    try {
      const [serverRows, skillRows] = await Promise.all([
        listMcpServers(),
        listSkills(),
      ]);
      servers.set(serverRows);
      skills.set(skillRows);
    } catch (error) {
      message.set(describeError(error));
    }
  };
  void load();

  const resetMcp = (): void => {
    name.set("");
    transport.set("http");
    endpoint.set("");
    command.set("");
    args.set("");
    bearer.set("");
    oauthEnabled.set(false);
    oauthClientId.set("");
    allowedTools.set("");
    approval.set("ask");
    mcpJson.set("");
    message.set(null);
  };

  const importMcpJson = async (): Promise<void> => {
    let inputs: McpJsonInput[];
    try {
      inputs = parseMcpJson(mcpJson().trim());
    } catch (error) {
      message.set(error instanceof Error ? error.message : "MCP JSON 解析失败");
      return;
    }
    message.set(null);
    busy.set(true);
    const imported: McpServer[] = [];
    const failures: string[] = [];
    try {
      for (const input of inputs) {
        try {
          imported.push(await createMcpServer(input));
        } catch (error) {
          failures.push(`${input.name}: ${describeError(error)}`);
        }
      }
      if (imported.length > 0) {
        servers.update((items) => [...items, ...imported]);
      }
      if (failures.length > 0) {
        message.set(`已导入 ${imported.length} 个，失败 ${failures.length} 个：${failures[0]}`);
      } else {
        mcpOpen.set(false);
        resetMcp();
      }
    } finally {
      busy.set(false);
    }
  };

  const saveMcp = async (): Promise<void> => {
    const serverName = name().trim();
    const isHttp = transport() === "http";
    const target = isHttp ? endpoint().trim() : command().trim();
    if (!serverName || !target) {
      message.set(isHttp ? "请填写名称和 Endpoint" : "请填写名称和命令");
      return;
    }
    message.set(null);
    busy.set(true);
    try {
      const created = await createMcpServer({
        name: serverName,
        transport: transport(),
        endpoint: isHttp ? target : undefined,
        command: isHttp ? undefined : target,
        args: isHttp ? undefined : args().trim().split(/\s+/).filter(Boolean),
        bearer: bearer().trim() || undefined,
        oauth_enabled: isHttp && oauthEnabled(),
        oauth_client_id:
          isHttp && oauthEnabled() ? oauthClientId().trim() || undefined : undefined,
        allowed_tools: allowedTools().trim().split(/[\s,]+/).filter(Boolean),
        approval_policy: approval(),
        enabled: true,
      });
      servers.update((items) => [...items, created]);
      mcpOpen.set(false);
      resetMcp();
    } catch (error) {
      message.set(describeError(error));
    } finally {
      busy.set(false);
    }
  };

  const connectOAuth = async (
    server: McpServer,
    label?: string,
    accountHint?: string,
  ): Promise<void> => {
    message.set(null);
    busy.set(true);
    try {
      const started = await startMcpOAuth(server.id, {
        label: label?.trim() || undefined,
        account_hint: accountHint?.trim() || undefined,
      });
      await openUrl(started.authorization_url);
      message.set("已在浏览器打开 MCP 授权页面，完成后点击刷新");
      servers.set(await listMcpServers());
    } catch (error) {
      message.set(describeError(error));
    } finally {
      busy.set(false);
    }
  };

  const disconnectOAuth = async (server: McpServer, connectionId?: string): Promise<void> => {
    try {
      if (connectionId) {
        await disconnectMcpOAuthAccount(server.id, connectionId);
      } else {
        await disconnectMcpOAuth(server.id);
      }
      servers.set(await listMcpServers());
    } catch (error) {
      message.set(describeError(error));
    }
  };

  const makeDefault = async (server: McpServer, connectionId: string): Promise<void> => {
    try {
      await setDefaultMcpOAuthAccount(server.id, connectionId);
      servers.set(await listMcpServers());
    } catch (error) {
      message.set(describeError(error));
    }
  };

  const toggleMcp = async (server: McpServer): Promise<void> => {
    try {
      const updated = await updateMcpServer(server.id, { enabled: !server.enabled });
      servers.update((items) =>
        items.map((item) => (item.id === server.id ? updated : item)),
      );
    } catch (error) {
      message.set(describeError(error));
    }
  };

  const removeMcp = async (server: McpServer): Promise<void> => {
    const result = await AlertDialog.show({
      closeOnBackdropPress: true,
      title: "删除 MCP？",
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

  const resetSkillImport = (): void => {
    repositoryUrl.set("");
    markdown.set("");
    zipBase64.set("");
    zipName.set("");
    message.set(null);
  };

  const pickSkillZip = async (): Promise<void> => {
    message.set(null);
    try {
      const picked = await Picker.pickFiles({
        multiple: false,
        limit: 1,
        maxSize: 20 * 1024 * 1024,
        filters: [{ name: "Skill ZIP", extensions: ["zip"] }],
      });
      const file = picked[0];
      if (!file) return;
      if (!file.file || file.status === "tooLarge") {
        message.set("ZIP 包超过 20 MB 或无法读取");
        return;
      }
      zipName.set(file.name);
      zipBase64.set(bytesToBase64(new Uint8Array(await file.file.arrayBuffer())));
    } catch (error) {
      message.set(describeError(error));
    }
  };

  const saveSkillImport = async (): Promise<void> => {
    if (!repositoryUrl().trim() && !zipBase64() && !markdown().trim()) {
      message.set("请填写 Skill URL、粘贴 SKILL.md 或选择 ZIP 包");
      return;
    }
    message.set(null);
    busy.set(true);
    try {
      const imported = await importSkills({
        repository_url: repositoryUrl().trim() || undefined,
        markdown: markdown().trim() || undefined,
        zip_base64: zipBase64() || undefined,
        zip_name: zipName() || undefined,
      });
      skills.update((items) => [...imported, ...items]);
      skillOpen.set(false);
      resetSkillImport();
    } catch (error) {
      message.set(describeError(error));
    } finally {
      busy.set(false);
    }
  };

  const openSkillFile = async (path: string): Promise<void> => {
    const id = editingSkillId();
    if (!id) return;
    selectedSkillPath.set(path);
    skillFilesError.set(null);
    try {
      selectedSkillFile.set(await getSkillFile(id, path));
    } catch (error) {
      selectedSkillFile.set(null);
      skillFilesError.set(describeError(error));
    }
  };

  const loadSkillFiles = async (skillId: string): Promise<void> => {
    skillFilesError.set(null);
    try {
      const files = await listSkillFiles(skillId);
      skillFiles.set(files);
      if (files.length > 0) {
        await openSkillFile(files[0].path);
      } else {
        selectedSkillPath.set("");
        selectedSkillFile.set(null);
      }
    } catch (error) {
      skillFiles.set([]);
      selectedSkillFile.set(null);
      skillFilesError.set(describeError(error));
    }
  };

  const openSkillEdit = (skill: Skill): void => {
    editingSkillId.set(skill.id);
    skillName.set(skill.name);
    skillDescription.set(skill.description);
    skillVersion.set(skill.version);
    skillBody.set(skill.body);
    skillEnabled.set(skill.enabled);
    void loadSkillFiles(skill.id);
  };

  const saveSkillEdit = async (): Promise<void> => {
    const id = editingSkillId();
    if (!id || !skillName().trim() || !skillBody().trim()) return;
    try {
      const updated = await updateSkill(id, {
        name: skillName().trim(),
        description: skillDescription().trim(),
        version: skillVersion().trim(),
        body: skillBody().trim(),
        enabled: skillEnabled(),
      });
      skills.update((items) =>
        items.map((item) => (item.id === id ? updated : item)),
      );
      editingSkillId.set(null);
    } catch (error) {
      message.set(describeError(error));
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

  return (
    <View class="flex-1">
      <Scroll style={{ flex: 1 }} contentStyle={{ padding: 20, gap: 16 }}>
        <View class="flex-row items-center justify-between gap-3">
          <View class="flex-row items-center gap-1 rounded-(--radius) bg-muted p-1">
            <Button
              testID="mcp-skill-tab-mcp"
              onPress={() => section.set("mcp")}
              class={section() === "mcp" ? "rounded-[6px] bg-background px-4 py-2 shadow-sm" : "rounded-[6px] px-4 py-2 active:bg-background/70"}
            >
              <Text class="text-sm font-medium text-foreground">MCP · {servers().length}</Text>
            </Button>
            <Button
              testID="mcp-skill-tab-skill"
              onPress={() => section.set("skill")}
              class={section() === "skill" ? "rounded-[6px] bg-background px-4 py-2 shadow-sm" : "rounded-[6px] px-4 py-2 active:bg-background/70"}
            >
              <Text class="text-sm font-medium text-foreground">Skill · {skills().length}</Text>
            </Button>
          </View>
          <View class="flex-row items-center gap-2">
            <Button
              testID={section() === "mcp" ? "mcp-refresh" : "skill-refresh"}
              onPress={() => { void load(); }}
              class="rounded-(--radius) border border-border px-3 py-2.5"
            >
              <Text class="text-sm text-foreground">刷新</Text>
            </Button>
            <Button
              testID={section() === "mcp" ? "mcp-import" : "skill-import-open"}
              onPress={() => {
                message.set(null);
                if (section() === "mcp") {
                  resetMcp();
                  mcpOpen.set(true);
                } else {
                  resetSkillImport();
                  skillOpen.set(true);
                }
              }}
              class="rounded-(--radius) bg-primary px-4 py-2.5 active:bg-primary/90"
            >
              <Text class="text-sm text-primary-foreground">
                {section() === "mcp" ? "导入 MCP" : "导入 Skill"}
              </Text>
            </Button>
          </View>
        </View>

        <If when={message()}>
          {(text) => (
            <Text testID="mcp-oauth-message" class="text-xs text-destructive">{text()}</Text>
          )}
        </If>

        <If when={section() === "mcp"}>
          <View class="gap-3">
            <If when={servers().length === 0}>
              <View class="items-center gap-2 rounded-(--radius) border border-dashed border-border p-8">
                <Text class="text-sm text-foreground">尚未配置 MCP</Text>
                <Text class="text-xs text-muted-foreground">点击“导入 MCP”添加 HTTP 或 stdio 服务</Text>
              </View>
            </If>
            <Each of={servers()} key={(server) => server.id}>
              {(server) => (
                <View testID={`mcp-row-${server().id}`} class="gap-3 rounded-(--radius) border border-border bg-card p-4">
                  <View class="flex-row items-center gap-2">
                    <Text class="flex-1 text-sm font-semibold text-foreground">{server().name}</Text>
                    <Text class="rounded-full bg-secondary px-2 py-0.5 text-[11px] text-muted-foreground">
                      {server().transport} · {server().enabled ? "已启用" : "已停用"}
                    </Text>
                  </View>
                  <Text class="text-xs text-muted-foreground">{server().endpoint ?? server().command ?? ""}</Text>
                  <If when={server().has_bearer}>
                    <Text class="text-xs text-muted-foreground">token 已加密</Text>
                  </If>
                  <If when={server().oauth_enabled}>
                    <View class="gap-2 rounded-(--radius) bg-muted/50 p-2">
                      <Text class="text-xs font-medium text-foreground">OAuth 账号</Text>
                      <Each of={server().oauth_connections ?? []} key={(connection) => connection.id}>
                        {(connection) => (
                          <View
                            testID={`mcp-oauth-account-${server().id}-${connection().id}`}
                            class="flex-row items-center gap-2"
                          >
                            <Text class="flex-1 text-xs text-foreground">
                              {connection().label}{connection().is_default ? " · 默认" : ""}
                            </Text>
                            <If when={!connection().is_default}>
                              <Button
                                testID={`mcp-oauth-default-${server().id}-${connection().id}`}
                                onPress={() => { void makeDefault(server(), connection().id); }}
                                class="px-2 py-1"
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
                              onPress={() => {
                                void disconnectOAuth(
                                  server(),
                                  (server().oauth_connections?.length ?? 0) === 1
                                    ? undefined
                                    : connection().id,
                                );
                              }}
                              class="px-2 py-1"
                            >
                              <Text class="text-[11px] text-destructive">断开</Text>
                            </Button>
                          </View>
                        )}
                      </Each>
                      <Button
                        testID={
                          (server().oauth_connections?.length ?? 0) === 0
                            ? `mcp-oauth-connect-${server().id}`
                            : `mcp-oauth-add-${server().id}`
                        }
                        disabled={busy()}
                        onPress={() => {
                          if ((server().oauth_connections?.length ?? 0) === 0) {
                            void connectOAuth(server());
                          } else {
                            oauthAccountLabel.set("");
                            oauthAccountHint.set("");
                            oauthDialogServer.set(server());
                          }
                        }}
                        class="items-center rounded-(--radius) border border-primary/40 px-3 py-2"
                      >
                        <Text class="text-xs text-primary">使用 OAuth 授权</Text>
                      </Button>
                    </View>
                  </If>
                  <View class="flex-row gap-2">
                    <Button onPress={() => { void toggleMcp(server()); }} class="rounded-(--radius) border border-border px-3 py-1.5">
                      <Text class="text-xs text-foreground">{server().enabled ? "停用" : "启用"}</Text>
                    </Button>
                    <Button onPress={() => { void removeMcp(server()); }} class="rounded-(--radius) px-3 py-1.5">
                      <Text class="text-xs text-destructive">删除</Text>
                    </Button>
                  </View>
                </View>
              )}
            </Each>
          </View>
        </If>

        <If when={section() === "skill"}>
          <View class="gap-3">
            <If when={skills().length === 0}>
              <View class="items-center gap-2 rounded-(--radius) border border-dashed border-border p-8">
                <Text class="text-sm text-foreground">尚未配置 Skill</Text>
                <Text class="text-xs text-muted-foreground">点击“导入 Skill”添加 URL 或 ZIP 包</Text>
              </View>
            </If>
            <Each of={skills()} key={(skill) => skill.id}>
              {(skill) => (
                <View testID={`skill-row-${skill().id}`} class="flex-row items-center gap-2 rounded-(--radius) border border-border bg-card p-4">
                  <View class="flex-1">
                    <Text class="text-sm font-semibold text-foreground">
                      {skill().name}{skill().version ? ` · ${skill().version}` : ""}{skill().enabled ? "" : "（已停用）"}
                    </Text>
                    <Text class="text-xs text-muted-foreground" style={{ numberOfLines: 2 }}>{skill().description}</Text>
                  </View>
                  <Button testID={`skill-edit-${skill().id}`} onPress={() => openSkillEdit(skill())} class="px-2 py-1">
                    <Text class="text-xs text-primary">编辑</Text>
                  </Button>
                  <Button testID={`skill-delete-${skill().id}`} onPress={() => { void removeSkill(skill()); }} class="px-2 py-1">
                    <Text class="text-xs text-destructive">删除</Text>
                  </Button>
                </View>
              )}
            </Each>
          </View>
        </If>
      </Scroll>

      <Dialog closeOnBackdropPress={true}
        open={mcpOpen()}
        onOpenChange={({ open }) => mcpOpen.set(open)}
        testID="mcp-import-dialog"
        class="m-auto w-[560px] gap-3 rounded-xl bg-background p-5"
      >
        <Text class="text-lg font-semibold text-foreground">导入 MCP</Text>
        <Text class="text-xs font-medium text-muted-foreground">或手动填写单个服务</Text>
        <Input testID="mcp-name-input" value={name()} onChange={({ value }) => name.set(value)} placeholder="名称" style={fieldStyle} />
        <View class="flex-row gap-2">
          <Button testID="mcp-transport-http" onPress={() => transport.set("http")} class={transport() === "http" ? "rounded-(--radius) bg-primary/10 px-3 py-2" : "rounded-(--radius) px-3 py-2 active:bg-muted"}>
            <Text class="text-xs text-foreground">HTTP</Text>
          </Button>
          <Button testID="mcp-transport-stdio" onPress={() => transport.set("stdio")} class={transport() === "stdio" ? "rounded-(--radius) bg-primary/10 px-3 py-2" : "rounded-(--radius) px-3 py-2 active:bg-muted"}>
            <Text class="text-xs text-foreground">stdio</Text>
          </Button>
        </View>
        <If when={transport() === "http"} else={
          <View class="gap-2">
            <Input testID="mcp-command-input" value={command()} onChange={({ value }) => command.set(value)} placeholder="命令" style={fieldStyle} />
            <Input testID="mcp-args-input" value={args()} onChange={({ value }) => args.set(value)} placeholder="参数（空格分隔）" style={fieldStyle} />
            <View class="gap-2 rounded-(--radius) border border-border bg-muted/40 p-3">
              <Text class="text-sm font-medium text-foreground">stdio JSON 一键导入</Text>
              <Text class="text-xs text-muted-foreground">
                支持 mcpServers 对象与 command / args 配置
              </Text>
              <Input
                testID="mcp-stdio-json-input"
                value={mcpJson()}
                onChange={({ value }) => mcpJson.set(value)}
                placeholder={'{"mcpServers":{"local":{"command":"npx","args":["-y","@modelcontextprotocol/server-filesystem"]}}}'}
                multiline
                autoCapitalize="none"
                autoCorrect={false}
                style={{ ...fieldStyle, minHeight: 92 }}
              />
              <Button
                testID="mcp-stdio-json-import"
                disabled={busy() || !mcpJson().trim()}
                onPress={() => { void importMcpJson(); }}
                class="items-center rounded-(--radius) bg-primary px-3 py-2 active:bg-primary/90 disabled:opacity-50"
              >
                <Text class="text-sm text-primary-foreground">一键导入 JSON</Text>
              </Button>
            </View>
          </View>
        }>
          <View class="gap-2">
            <Input testID="mcp-endpoint-input" value={endpoint()} onChange={({ value }) => endpoint.set(value)} placeholder="https://mcp.example.com/mcp" style={fieldStyle} />
            <View class="gap-2 rounded-(--radius) border border-border bg-muted/40 p-3">
              <Text class="text-sm font-medium text-foreground">HTTP JSON 一键导入</Text>
              <Text class="text-xs text-muted-foreground">
                支持 mcpServers 对象、HTTP URL 和 Authorization Header
              </Text>
              <Input
                testID="mcp-json-input"
                value={mcpJson()}
                onChange={({ value }) => mcpJson.set(value)}
                placeholder={'{"mcpServers":{"docs":{"url":"https://mcp.example.com/mcp"}}}'}
                multiline
                autoCapitalize="none"
                autoCorrect={false}
                style={{ ...fieldStyle, minHeight: 92 }}
              />
              <Button
                testID="mcp-json-import"
                disabled={busy() || !mcpJson().trim()}
                onPress={() => { void importMcpJson(); }}
                class="items-center rounded-(--radius) bg-primary px-3 py-2 active:bg-primary/90 disabled:opacity-50"
              >
                <Text class="text-sm text-primary-foreground">一键导入 JSON</Text>
              </Button>
            </View>
          </View>
        </If>
        <Input testID="mcp-bearer-input" value={bearer()} onChange={({ value }) => bearer.set(value)} placeholder="Bearer Token（可选）" masked style={fieldStyle} />
        <If when={transport() === "http"}>
          <Checkbox testID="mcp-oauth-enabled" checked={oauthEnabled()} onChange={({ checked }) => oauthEnabled.set(checked)} class="flex-row items-center gap-2">
            <Text class="text-sm text-foreground">使用 OAuth 认证</Text>
          </Checkbox>
          <If when={oauthEnabled()}>
            <Input testID="mcp-oauth-client-id" value={oauthClientId()} onChange={({ value }) => oauthClientId.set(value)} placeholder="Client ID（可选）" style={fieldStyle} />
          </If>
        </If>
        <Input testID="mcp-tools-input" value={allowedTools()} onChange={({ value }) => allowedTools.set(value)} placeholder="工具白名单（逗号分隔）" style={fieldStyle} />
        <View class="flex-row justify-end gap-2">
          <Button onPress={() => mcpOpen.set(false)} class="rounded-(--radius) px-4 py-2"><Text class="text-sm text-foreground">取消</Text></Button>
          <Button testID="mcp-create" disabled={busy()} onPress={() => { void saveMcp(); }} class="rounded-(--radius) bg-primary px-4 py-2"><Text class="text-sm text-primary-foreground">保存</Text></Button>
        </View>
      </Dialog>

      <Dialog closeOnBackdropPress={true}
        open={skillOpen()}
        onOpenChange={({ open }) => skillOpen.set(open)}
        testID="skill-import-dialog"
        class="m-auto w-[560px] gap-3 rounded-xl bg-background p-5"
      >
        <Text class="text-lg font-semibold text-foreground">导入 Skill</Text>
        <Input testID="skill-repository-input" value={repositoryUrl()} onChange={({ value }) => repositoryUrl.set(value)} placeholder="Git 仓库 URL" style={fieldStyle} />
        <Input testID="skill-markdown-input" value={markdown()} onChange={({ value }) => markdown.set(value)} placeholder="或粘贴单个 SKILL.md" multiline style={{ ...fieldStyle, minHeight: 88 }} />
        <View class="items-center gap-2 rounded-(--radius) border border-dashed border-border p-4">
          <Text class="text-sm text-foreground">{zipName() || "选择 Skill ZIP 包"}</Text>
          <Button testID="skill-zip-pick" onPress={() => { void pickSkillZip(); }} class="rounded-(--radius) border border-border px-3 py-2">
            <Text class="text-xs text-foreground">选择 ZIP</Text>
          </Button>
        </View>
        <View class="flex-row justify-end gap-2">
          <Button onPress={() => skillOpen.set(false)} class="rounded-(--radius) px-4 py-2"><Text class="text-sm text-foreground">取消</Text></Button>
          <Button testID="skill-import" disabled={busy()} onPress={() => { void saveSkillImport(); }} class="rounded-(--radius) bg-primary px-4 py-2"><Text class="text-sm text-primary-foreground">导入</Text></Button>
        </View>
      </Dialog>

      <Dialog closeOnBackdropPress={true} open={editingSkillId() !== null} onOpenChange={({ open }) => { if (!open) editingSkillId.set(null); }} testID="skill-editor" class="m-auto w-[880px] gap-3 rounded-xl bg-background p-5" style={{ maxWidth: 720 }}>
        <Text class="text-lg font-semibold text-foreground">编辑 Skill</Text>
        <Input testID="skill-edit-name" value={skillName()} onChange={({ value }) => skillName.set(value)} placeholder="名称" style={fieldStyle} />
        <Input testID="skill-edit-description" value={skillDescription()} onChange={({ value }) => skillDescription.set(value)} placeholder="描述" style={fieldStyle} />
        <Input testID="skill-edit-version" value={skillVersion()} onChange={({ value }) => skillVersion.set(value)} placeholder="版本" style={fieldStyle} />
        <Input testID="skill-edit-body" value={skillBody()} onChange={({ value }) => skillBody.set(value)} placeholder="指令正文" multiline style={{ ...fieldStyle, minHeight: 120 }} />
        <View class="h-[260px] flex-row gap-3 rounded-(--radius) border border-border">
          <Scroll class="w-[250px] border-r border-border" contentStyle={{ padding: 8, gap: 3 }}>
            <Text class="px-2 pb-1 text-xs font-semibold text-foreground">文件目录</Text>
            <If when={skillFilesError()}>
              {(text) => <Text class="p-2 text-xs text-destructive">{text()}</Text>}
            </If>
            <Each of={skillFiles()} key={(file) => file.path}>
              {(file) => (
                <Button
                  testID={`skill-file-${file().path}`}
                  onPress={() => {
                    void openSkillFile(file().path);
                  }}
                  class={
                    selectedSkillPath() === file().path
                      ? "rounded-[6px] bg-primary/10 px-2 py-1.5"
                      : "rounded-[6px] px-2 py-1.5 active:bg-muted"
                  }
                  style={{ paddingLeft: 8 + (file().path.split("/").length - 1) * 12 }}
                >
                  <Text class="text-left text-xs text-foreground">{file().path}</Text>
                </Button>
              )}
            </Each>
          </Scroll>
          <Scroll class="min-w-0 flex-1" contentStyle={{ padding: 12, gap: 8 }}>
            <If when={selectedSkillFile()}>
              {(file) => (
                <View class="gap-2">
                  <View class="flex-row items-center justify-between gap-2">
                    <Text class="text-xs font-semibold text-foreground">{file().path}</Text>
                    <Text class="text-[11px] text-muted-foreground">
                      v{file().revision} · {file().mime} · {file().size_bytes} B
                    </Text>
                  </View>
                  <If when={file().kind === "text"}>
                    <Text testID="skill-file-content" class="text-xs text-foreground" style={{ fontFamily: "monospace" }}>
                      {file().content ?? ""}
                    </Text>
                  </If>
                  <If when={file().kind === "image" && Boolean(file().content_base64)}>
                    <Image
                      src={`data:${file().mime};base64,${file().content_base64 ?? ""}`}
                      style={{ width: 360, height: 180, borderRadius: 6 }}
                    />
                  </If>
                  <If when={file().kind !== "text" && file().kind !== "image"}>
                    <Text class="text-xs text-muted-foreground">
                      此文件为 {file().kind} 格式，可打开原文件查看。
                    </Text>
                    <Button
                      onPress={() => {
                        void openUrl(
                          `data:${file().mime};base64,${file().content_base64 ?? ""}`,
                        ).catch(() => {});
                      }}
                      class="self-start rounded-(--radius) border border-border px-3 py-1.5 active:bg-muted"
                    >
                      <Text class="text-xs text-foreground">打开文件</Text>
                    </Button>
                  </If>
                </View>
              )}
            </If>
          </Scroll>
        </View>
        <Checkbox testID="skill-edit-enabled" checked={skillEnabled()} onChange={({ checked }) => skillEnabled.set(checked)} class="flex-row items-center gap-2">
          <Text class="text-sm text-foreground">启用此 Skill</Text>
        </Checkbox>
        <View class="flex-row justify-end gap-2">
          <Button testID="skill-edit-cancel" onPress={() => editingSkillId.set(null)} class="rounded-(--radius) px-4 py-2"><Text class="text-sm text-foreground">取消</Text></Button>
          <Button testID="skill-edit-save" onPress={() => { void saveSkillEdit(); }} class="rounded-(--radius) bg-primary px-4 py-2"><Text class="text-sm text-primary-foreground">保存</Text></Button>
        </View>
      </Dialog>

      <If when={oauthDialogServer()}>
        {(server) => (
          <Dialog closeOnBackdropPress={true}
            open={true}
            onOpenChange={({ open }) => { if (!open) oauthDialogServer.set(null); }}
            testID="mcp-oauth-account-dialog"
            class="m-auto w-[460px] gap-3 rounded-xl bg-background p-5"
          >
            <Text class="text-base font-semibold text-foreground">添加 OAuth 账号 · {server().name}</Text>
            <Input testID="mcp-oauth-account-label" value={oauthAccountLabel()} onChange={({ value }) => oauthAccountLabel.set(value)} placeholder="账号标签（如 工作、个人）" style={fieldStyle} />
            <Input testID="mcp-oauth-account-hint" value={oauthAccountHint()} onChange={({ value }) => oauthAccountHint.set(value)} placeholder="账号提示（可选）" style={fieldStyle} />
            <View class="flex-row justify-end gap-2">
              <Button testID="mcp-oauth-account-cancel" onPress={() => oauthDialogServer.set(null)} class="rounded-(--radius) px-3 py-2">
                <Text class="text-sm text-foreground">取消</Text>
              </Button>
              <Button
                testID="mcp-oauth-account-save"
                disabled={busy()}
                onPress={() => {
                  const current = oauthDialogServer();
                  if (!current) return;
                  oauthDialogServer.set(null);
                  void connectOAuth(current, oauthAccountLabel(), oauthAccountHint());
                }}
                class="rounded-(--radius) bg-primary px-3 py-2"
              >
                <Text class="text-sm text-primary-foreground">继续授权</Text>
              </Button>
            </View>
          </Dialog>
        )}
      </If>
    </View>
  );
}
