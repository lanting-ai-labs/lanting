import { Scroll, signal, Text, token, View, windowSize } from "nsh";
import type { Accessor } from "nsh";
import { AlertDialog, Button, Input, Select } from "nsh/base";

import {
  createCredential,
  deleteCredential,
  listCredentials,
  listModelProviders,
  updateCredential,
} from "../api";
import type { Credential, ModelProviderOption } from "../api";
import {
  beginOidcLogin,
  beginSamlLogin,
  getOidcConfig,
  samlLoginAvailable,
  saveOidcConfig,
} from "../auth";
import { describeError } from "../format";
import { ComputerPanel } from "./ComputerPanel";
import { ConnectorsPanel } from "./ConnectorsPanel";
import { ExtensionConfigPanel } from "./IntegrationsPanel";
import { AgentsPanel } from "./AgentsPanel";
import { ApiKeysPanel } from "./ApiKeysPanel";
import { AuditPanel } from "./AuditPanel";
import { FileLibraryPanel } from "./FileLibraryPanel";
import { McpSkillPanel } from "./McpSkillPanel";
import { KnowledgePanel } from "./KnowledgePanel";
import { ImportPanel } from "./ImportPanel";
import { MemoryPanel } from "./MemoryPanel";
import { MediaPanel } from "./MediaPanel";
import { ModelConfigPanel } from "./ModelConfigPanel";
import { ModelServicesPanel } from "./ModelServicesPanel";
import { PlatformAdminPanel } from "./PlatformAdminPanel";
import { WorkspaceModelsPanel } from "./WorkspaceModelsPanel";
import { PolicyPanel } from "./PolicyPanel";
import { PluginsPanel } from "./PluginsPanel";
import { ProfilePanel } from "./ProfilePanel";
import { ServerPanel } from "./ServerPanel";
import { UsagePanel } from "./UsagePanel";
import { WorkspacePanel } from "./WorkspacePanel";
import type { StoredAccount } from "../vault";
import { UiIcon } from "./UiIcon";
import type { UiIconName } from "./UiIcon";

export type SettingsTab =
  | "profile"
  | "credentials"
  | "import"
  | "knowledge"
  | "media"
  | "files"
  | "usage"
  | "computers"
  | "memories"
  | "agents"
  | "connectors"
  | "integrations"
  | "extensionConfig"
  | "plugins"
  | "policy"
  | "workspace"
  | "server"
  | "apiKeys"
  | "audit";

export interface SettingsPanelProps {
  initialTab?: SettingsTab;
  experimental?: boolean;
  canReadAudit?: boolean;
  canManageCredentials?: boolean;
  canImport?: boolean;
  activeProjectId?: string | null;
  onProfileUpdated?: () => void;
  onWorkspaceDefaultsChanged?: (defaultModel: string | null) => void;
  onLockedChatPinChanged?: () => void;
  onOpenSession?: (sessionId: string) => void;
  onLogout?: () => void;
  onServerChanged?: () => void;
  onPluginsChanged?: () => void;
  onModelsChanged?: () => void;
  onClose?: () => void;
  accounts?: Accessor<StoredAccount[]>;
  activeAccountId?: Accessor<string | null>;
  onSwitchAccount?: (userId: string) => void;
  onAddAccount?: () => void;
}

interface SettingsTabItem {
  id: SettingsTab;
  label: string;
  icon: UiIconName;
  group: "账户与空间" | "配置" | "资源" | "扩展" | "管理与洞察";
}

const SETTINGS_TABS: SettingsTabItem[] = [
  { id: "profile", label: "个人", icon: "user", group: "账户与空间" },
  { id: "workspace", label: "团队", icon: "users", group: "账户与空间" },
  { id: "server", label: "服务端", icon: "monitor", group: "账户与空间" },
  { id: "credentials", label: "模型配置", icon: "key-round", group: "配置" },
  { id: "import", label: "导入", icon: "import", group: "配置" },
  { id: "apiKeys", label: "个人授权", icon: "shield", group: "配置" },
  { id: "knowledge", label: "知识库", icon: "library", group: "资源" },
  { id: "media", label: "媒体库", icon: "images", group: "资源" },
  { id: "files", label: "文件库", icon: "folder", group: "资源" },
  { id: "memories", label: "记忆", icon: "sparkles", group: "资源" },
  { id: "computers", label: "云电脑", icon: "monitor", group: "扩展" },
  { id: "agents", label: "Agents", icon: "bot", group: "扩展" },
  { id: "connectors", label: "连接器", icon: "share", group: "扩展" },
  { id: "integrations", label: "MCP / Skill", icon: "plug", group: "扩展" },
  { id: "extensionConfig", label: "扩展配置", icon: "settings", group: "扩展" },
  { id: "plugins", label: "插件市场", icon: "sparkles", group: "扩展" },
  { id: "usage", label: "用量", icon: "activity", group: "管理与洞察" },
  { id: "policy", label: "策略", icon: "settings", group: "管理与洞察" },
  { id: "audit", label: "审计", icon: "file-text", group: "管理与洞察" },
];

const fieldStyle = () => ({
  paddingHorizontal: 10,
  paddingVertical: 10,
  borderWidth: 1,
  borderColor: token("input"),
  borderRadius: 8,
});

const fallbackCredentialProviders: ModelProviderOption[] = [
  { id: "openai", name: "OpenAI" },
  { id: "anthropic", name: "Anthropic" },
  { id: "gemini", name: "Gemini" },
  { id: "openai-compat", name: "OpenAI-compatible" },
];

export function SettingsPanel(props: SettingsPanelProps) {
  const credentials = signal<Credential[]>([]);
  const credentialProviders = signal<ModelProviderOption[]>(fallbackCredentialProviders);
  const provider = signal("openai");
  const baseUrl = signal("https://api.openai.com/v1");
  const label = signal("");
  const apiKey = signal("");
  const editingCredentialId = signal<string | null>(null);
  const message = signal<string | null>(null);
  const legacyModelUi = signal(false);
  const busy = signal(false);
  const tab = signal<SettingsTab>(props.initialTab ?? "credentials");
  const mobileDetail = signal(false);
  const oidcIssuer = signal("");
  const oidcClientId = signal("");
  const oidcRedirectUri = signal("");
  const oidcBusy = signal(false);
  const samlAvailable = signal(false);
  const samlBusy = signal(false);

  const loadOidc = async (): Promise<void> => {
    try {
      const [config, saml] = await Promise.all([
        getOidcConfig(),
        samlLoginAvailable(),
      ]);
      oidcIssuer.set(config.issuer);
      oidcClientId.set(config.clientId);
      oidcRedirectUri.set(config.redirectUri);
      samlAvailable.set(saml);
    } catch (error) {
      message.set(describeError(error));
    }
  };

  const loginSaml = async (): Promise<void> => {
    message.set(null);
    samlBusy.set(true);
    try {
      await beginSamlLogin();
      message.set("已在系统浏览器打开企业登录页");
    } catch (error) {
      message.set(describeError(error));
    } finally {
      samlBusy.set(false);
    }
  };

  const loginOidc = async (): Promise<void> => {
    message.set(null);
    oidcBusy.set(true);
    try {
      const config = {
        issuer: oidcIssuer().trim(),
        clientId: oidcClientId().trim(),
        redirectUri: oidcRedirectUri().trim(),
      };
      if (!config.issuer || !config.clientId || !config.redirectUri) {
        throw new Error("请填写 issuer、client_id 和 redirect_uri");
      }
      await saveOidcConfig(config);
      await beginOidcLogin(config);
      message.set("已在系统浏览器打开登录页");
    } catch (error) {
      message.set(describeError(error));
    } finally {
      oidcBusy.set(false);
    }
  };

  const loadCredentials = async (): Promise<void> => {
    try {
      const list = await listCredentials();
      credentials.set(list);
    } catch (error) {
      message.set(describeError(error));
    }
  };

  const loadCredentialProviders = async (): Promise<void> => {
    try {
      const providers = await listModelProviders();
      if (providers.length > 0) {
        credentialProviders.set(providers);
        if (!providers.some((item) => item.id === provider())) {
          provider.set(providers[0].id);
        }
      }
    } catch {
      // Older gateways may not expose /providers; keep the built-in catalogue.
    }
  };

  const addCredential = async (): Promise<void> => {
    const providerValue = provider().trim();
    const keyValue = apiKey().trim();
    const baseUrlValue = baseUrl().trim();
    if (!providerValue || !baseUrlValue || (!editingCredentialId() && !keyValue)) {
      message.set("请选择模型服务并填写 Base URL 和 API Key");
      return;
    }
    message.set(null);
    busy.set(true);
    try {
      const saved = editingCredentialId()
        ? await updateCredential(editingCredentialId()!, {
            base_url: baseUrlValue,
            label: label().trim(),
            api_key: keyValue || undefined,
          })
        : await createCredential({
            provider: providerValue,
            base_url: baseUrlValue,
            label: label().trim() || undefined,
            api_key: keyValue,
          });
      credentials.update((list) =>
        list.some((item) => item.id === saved.id)
          ? list.map((item) => (item.id === saved.id ? saved : item))
          : [...list, saved],
      );
      apiKey.set("");
      label.set("");
      editingCredentialId.set(null);
    } catch (error) {
      message.set(describeError(error));
    } finally {
      busy.set(false);
    }
  };

  const editCredential = (credential: Credential): void => {
    editingCredentialId.set(credential.id);
    provider.set(credential.provider);
    baseUrl.set(credential.base_url);
    label.set(credential.label ?? "");
    apiKey.set("");
    message.set(null);
  };

  const removeCredential = async (id: string): Promise<void> => {
    const result = await AlertDialog.show({
      closeOnBackdropPress: true,
      title: "删除模型服务密钥？",
      description: "删除后需要重新录入 API Key。",
      actions: [
        { id: "cancel", label: "取消", role: "cancel" },
        { id: "delete", label: "删除", role: "destructive" },
      ],
    });
    if (result.action !== "delete") return;
    message.set(null);
    try {
      await deleteCredential(id);
      credentials.update((list) => list.filter((item) => item.id !== id));
    } catch (error) {
      message.set(describeError(error));
    }
  };

  void loadCredentials();
  void loadCredentialProviders();
  void loadOidc();

  const narrow = (): boolean => windowSize().width < 720;
  const tabTestId = (id: SettingsTab): string =>
    id === "apiKeys" ? "settings-tab-api-keys" : `settings-tab-${id}`;
  const visibleTabs = (): SettingsTabItem[] =>
    SETTINGS_TABS.filter((item) => {
      if (item.id === "import") return props.canImport ?? true;
      if (item.id === "computers" || item.id === "agents") {
        return props.experimental ?? true;
      }
      if (item.id === "audit") return Boolean(props.canReadAudit);
      return true;
    });
  const activeTabLabel = (): string =>
    SETTINGS_TABS.find((item) => item.id === tab())?.label ?? "设置";
  const visibleTabGroups = (): Array<{
    label: SettingsTabItem["group"];
    items: SettingsTabItem[];
  }> => {
    const groups: SettingsTabItem["group"][] = [
      "账户与空间",
      "配置",
      "资源",
      "扩展",
      "管理与洞察",
    ];
    return groups
      .map((label) => ({
        label,
        items: visibleTabs().filter((item) => item.group === label),
      }))
      .filter((group) => group.items.length > 0);
  };
  const openTab = (id: SettingsTab): void => {
    tab.set(id);
    mobileDetail.set(true);
  };

  return (
    <View class="flex-1 flex-row overflow-hidden bg-background">
      <If when={!narrow()}>
        <View class="w-[232px] border-r border-sidebar-border bg-sidebar">
          <View class="h-16 justify-center px-5">
            <Text class="text-[18px] font-semibold text-sidebar-foreground">设置</Text>
          </View>
          <Scroll
            style={{ flex: 1 }}
            contentStyle={{ paddingHorizontal: 10, paddingBottom: 16, gap: 16 }}
          >
            <Each of={visibleTabGroups()} key={(group) => group.label}>
              {(group) => (
                <View class="gap-1">
                  <Text class="px-3 pb-1 text-[11px] font-semibold text-muted-foreground">
                    {group().label}
                  </Text>
                  <Each of={group().items} key={(item) => item.id}>
                    {(item) => (
                      <Button
                        testID={tabTestId(item().id)}
                        onPress={() => openTab(item().id)}
                        class={
                          tab() === item().id
                            ? "h-10 flex-row items-center gap-3 rounded-[8px] bg-sidebar-accent px-3"
                            : "h-10 flex-row items-center gap-3 rounded-[8px] px-3 active:bg-sidebar-accent"
                        }
                      >
                        <UiIcon
                          name={item().icon}
                          size={17}
                          color={
                            tab() === item().id
                              ? token("sidebar-accent-foreground")
                              : token("muted-foreground")
                          }
                        />
                        <Text
                          class={
                            tab() === item().id
                              ? "text-sm font-medium text-sidebar-foreground"
                              : "text-sm text-sidebar-foreground"
                          }
                        >
                          {item().label}
                        </Text>
                      </Button>
                    )}
                  </Each>
                </View>
              )}
            </Each>
          </Scroll>
        </View>
      </If>

      <View class="flex-1 bg-background">
        <View class="h-16 flex-row items-center justify-between border-b border-border px-4">
          <View class="flex-row items-center gap-2">
            <If when={narrow() && mobileDetail()}>
              <Button
                testID="settings-mobile-back"
                accessibilityLabel="返回设置列表"
                onPress={() => mobileDetail.set(false)}
                class="h-9 w-9 items-center justify-center rounded-[8px] active:bg-accent"
              >
                <Text class="text-2xl text-foreground">‹</Text>
              </Button>
            </If>
            <Text class="text-[18px] font-semibold text-foreground">
              {narrow() && !mobileDetail() ? "设置" : activeTabLabel()}
            </Text>
          </View>
          <If when={props.onClose}>
            <Button
              testID="settings-close"
              accessibilityLabel="关闭设置"
              onPress={() => props.onClose?.()}
              class="h-9 w-9 items-center justify-center rounded-[8px] active:bg-accent"
            >
              <UiIcon name="x" size={19} color={token("foreground")} />
            </Button>
          </If>
        </View>

        <If when={narrow() && !mobileDetail()}>
          <Scroll
            style={{ flex: 1 }}
            contentStyle={{ paddingHorizontal: 16, paddingVertical: 18, gap: 20 }}
          >
            <Each of={visibleTabGroups()} key={(group) => group.label}>
              {(group) => (
                <View class="gap-2">
                  <Text class="px-1 text-xs font-semibold text-muted-foreground">
                    {group().label}
                  </Text>
                  <View class="overflow-hidden rounded-(--radius) border border-border bg-card">
                    <Each of={group().items} key={(item) => item.id}>
                      {(item) => (
                        <Button
                          testID={tabTestId(item().id)}
                          onPress={() => openTab(item().id)}
                          class="h-12 flex-row items-center gap-3 border-b border-border px-3 active:bg-accent"
                        >
                          <View class="h-8 w-8 items-center justify-center rounded-[8px] bg-secondary">
                            <UiIcon
                              name={item().icon}
                              size={16}
                              color={token("foreground")}
                            />
                          </View>
                          <Text class="flex-1 text-sm font-medium text-foreground">
                            {item().label}
                          </Text>
                          <Text class="text-lg text-muted-foreground">›</Text>
                        </Button>
                      )}
                    </Each>
                  </View>
                </View>
              )}
            </Each>
          </Scroll>
        </If>

        <If when={!narrow() || mobileDetail()}>
          <View
            class="flex-1"
            style={{ width: "100%", maxWidth: 880, alignSelf: "center" }}
          >

      <If when={tab() === "profile"}>
        <ProfilePanel
          onUpdated={props.onProfileUpdated}
          onAccountDeleted={props.onLogout}
          onLockedChatPinChanged={props.onLockedChatPinChanged}
        />
      </If>
      <If when={tab() === "import"}>
        <ImportPanel onImported={props.onProfileUpdated} />
      </If>
      <If when={tab() === "knowledge"}>
        <KnowledgePanel activeProjectId={props.activeProjectId} />
      </If>
      <If when={tab() === "media"}>
        <MediaPanel />
      </If>
      <If when={tab() === "files"}>
        <Scroll style={{ flex: 1 }} contentStyle={{ padding: 20 }}>
          <FileLibraryPanel />
        </Scroll>
      </If>
      <If when={tab() === "usage"}>
        <UsagePanel />
      </If>
      <If when={(props.experimental ?? true) && tab() === "computers"}>
        <ComputerPanel />
      </If>
      <If when={tab() === "memories"}>
        <MemoryPanel onOpenSession={props.onOpenSession} />
      </If>
      <If when={(props.experimental ?? true) && tab() === "agents"}>
        <AgentsPanel />
      </If>
      <If when={tab() === "connectors"}>
        <ConnectorsPanel />
      </If>
      <If when={tab() === "integrations"}>
        <McpSkillPanel />
      </If>
      <If when={tab() === "extensionConfig"}>
        <ExtensionConfigPanel />
      </If>
      <If when={tab() === "plugins"}>
        <PluginsPanel onChanged={props.onPluginsChanged} />
      </If>
      <If when={tab() === "policy"}>
        <PolicyPanel
          onWorkspaceDefaultsChanged={props.onWorkspaceDefaultsChanged}
        />
      </If>
      <If when={tab() === "workspace"}>
        <WorkspacePanel
          onLogout={props.onLogout}
          accounts={props.accounts}
          activeAccountId={props.activeAccountId}
          onSwitchAccount={props.onSwitchAccount}
          onAddAccount={props.onAddAccount}
        />
      </If>
      <If when={tab() === "server"}>
        <Scroll style={{ flex: 1 }} contentStyle={{ padding: 20, gap: 16 }}>
          <ServerPanel onSaved={props.onServerChanged} />
          <View class="gap-2 rounded-(--radius) border border-border p-3">
            <View class="gap-0.5">
              <Text class="text-sm font-medium text-foreground">登录方式</Text>
              <Text class="text-xs text-muted-foreground">
                平台账号登录与 OAuth / 企业单点登录可以同时启用
              </Text>
            </View>
            <If when={samlAvailable()}>
              <Button
                testID="saml-login"
                onPress={() => {
                  void loginSaml();
                }}
                disabled={samlBusy()}
                class="items-center rounded-(--radius) bg-primary px-3 py-2 active:bg-primary/90 disabled:opacity-50"
              >
                <Text class="text-sm text-primary-foreground">
                  {samlBusy() ? "正在打开…" : "使用 SAML SSO 登录"}
                </Text>
              </Button>
            </If>
            <Text class="text-xs font-medium text-foreground">自定义 OIDC / OAuth</Text>
            <Input
              testID="oidc-issuer"
              value={oidcIssuer()}
              onChange={({ value }) => oidcIssuer.set(value)}
              placeholder="issuer"
              autoCapitalize="none"
              autoCorrect={false}
              style={fieldStyle()}
            />
            <Input
              testID="oidc-client-id"
              value={oidcClientId()}
              onChange={({ value }) => oidcClientId.set(value)}
              placeholder="client_id"
              autoCapitalize="none"
              autoCorrect={false}
              style={fieldStyle()}
            />
            <Input
              testID="oidc-redirect-uri"
              value={oidcRedirectUri()}
              onChange={({ value }) => oidcRedirectUri.set(value)}
              placeholder="http://127.0.0.1/callback"
              autoCapitalize="none"
              autoCorrect={false}
              style={fieldStyle()}
            />
            <Button
              testID="oidc-login"
              onPress={() => {
                void loginOidc();
              }}
              disabled={oidcBusy()}
              class="items-center rounded-(--radius) bg-primary px-3 py-2 active:bg-primary/90 disabled:opacity-50"
            >
              <Text class="text-sm text-primary-foreground">浏览器登录</Text>
            </Button>
            <If when={message()}>
              {(text) => (
                <Text testID="server-auth-message" class="text-xs text-primary">
                  {text()}
                </Text>
              )}
            </If>
          </View>
        </Scroll>
      </If>
      <If when={props.canManageCredentials && tab() === "apiKeys"}>
        <ApiKeysPanel canManageWorkspaceKeys={true} />
      </If>
      <If when={!props.canManageCredentials && tab() === "apiKeys"}>
        <ApiKeysPanel canManageWorkspaceKeys={false} />
      </If>
      <If when={props.canReadAudit && tab() === "audit"}>
        <AuditPanel />
      </If>

      <If when={tab() === "credentials"}>
        <Scroll style={{ flex: 1 }} contentStyle={{ padding: 20, gap: 16 }}>
          <ModelServicesPanel
            onChanged={props.onModelsChanged}
            onUnavailable={() => legacyModelUi.set(true)}
          />
          <PlatformAdminPanel />
        </Scroll>
      </If>
      <If when={legacyModelUi() && tab() === "credentials"}>
        <Scroll style={{ flex: 1 }} contentStyle={{ padding: 20, gap: 16 }}>
          <ModelConfigPanel
            canManageTeam={props.canManageCredentials}
            onChanged={props.onModelsChanged}
          />
          <If when={props.canManageCredentials}>
            <WorkspaceModelsPanel onChanged={props.onModelsChanged} />
          </If>

          <View class="gap-2 rounded-(--radius) border border-border p-3">
            <View class="gap-0.5">
              <Text class="text-sm font-medium text-foreground">
                平台模型服务凭据
              </Text>
              <Text class="text-xs text-muted-foreground">
                由平台统一调用模型服务，凭据仅在服务端加密保存
              </Text>
            </View>
            <If when={message()}>
              {(text) => (
                <View class="rounded-(--radius) border border-destructive/30 bg-destructive/10 px-2 py-1.5">
                  <Text class="text-xs text-destructive">{text()}</Text>
                </View>
              )}
            </If>
            <Select
              items={credentialProviders().map((item) => ({
                value: item.id,
                title: item.name,
              }))}
              value={provider()}
              onChange={({ value }) => {
                if (typeof value === "string") {
                  provider.set(value);
                  if (!editingCredentialId()) {
                    baseUrl.set(
                      value === "openai"
                        ? "https://api.openai.com/v1"
                        : value === "anthropic"
                          ? "https://api.anthropic.com"
                          : value === "gemini"
                            ? "https://generativelanguage.googleapis.com"
                            : "",
                    );
                  }
                }
              }}
              accessibilityLabel="模型服务类型"
              popupClass="rounded-xl border border-border bg-popover p-1.5 shadow-lg"
              backdropClass="bg-black/30"
              itemClass="rounded-lg px-2.5 py-2 text-sm text-popover-foreground focus:bg-accent selected:font-medium"
              trigger={
                <View
                  testID="credential-provider"
                  class="flex-row items-center justify-between gap-2 rounded-(--radius) border border-input bg-background px-2.5 py-2 active:bg-accent"
                >
                  <Text class="text-sm text-foreground">
                    {credentialProviders().find((item) => item.id === provider())?.name ??
                      provider()}
                  </Text>
                  <UiIcon
                    name="chevron-down"
                    size={13}
                    color={token("muted-foreground")}
                  />
                </View>
              }
            />
            <Input
              testID="credential-base-url"
              value={baseUrl()}
              onChange={({ value }) => baseUrl.set(value)}
              placeholder="Base URL"
              autoCapitalize="none"
              autoCorrect={false}
              style={fieldStyle()}
            />
            <Input
              testID="credential-label"
              value={label()}
              onChange={({ value }) => label.set(value)}
              placeholder="标签（可选）"
              style={fieldStyle()}
            />
            <Input
              testID="credential-key"
              value={apiKey()}
              onChange={({ value }) => apiKey.set(value)}
              placeholder="API key"
              masked
              autoCapitalize="none"
              autoCorrect={false}
              style={fieldStyle()}
            />
            <Button
              testID="credential-add"
              onPress={() => {
                void addCredential();
              }}
              disabled={busy()}
              class="items-center rounded-(--radius) bg-primary px-3 py-2 active:bg-primary/90 disabled:opacity-50"
            >
              <Text class="text-sm text-primary-foreground">
                {editingCredentialId() ? "更新凭据" : "保存凭据"}
              </Text>
            </Button>
            <If when={editingCredentialId()}>
              <Button
                onPress={() => {
                  editingCredentialId.set(null);
                  apiKey.set("");
                  label.set("");
                  message.set(null);
                }}
                class="items-center rounded-(--radius) border border-border px-3 py-2 active:bg-muted"
              >
                <Text class="text-xs text-foreground">取消编辑</Text>
              </Button>
            </If>

            <If
              when={credentials().length === 0}
              else={
                <View class="gap-2">
                  <Each of={credentials()} key={(credential) => credential.id}>
                    {(credential) => (
                      <View class="flex-row items-center justify-between rounded-(--radius) border border-border px-2 py-1.5">
                        <Text class="flex-1 text-sm text-foreground" style={{ numberOfLines: 1 }}>
                          {credential().provider}
                          {credential().label ? ` · ${credential().label}` : ""}
                        </Text>
                        <Button
                          testID={`credential-edit-${credential().id}`}
                          onPress={() => editCredential(credential())}
                          class="rounded-(--radius) px-2 py-1 active:bg-muted"
                        >
                          <Text class="text-xs text-foreground">编辑</Text>
                        </Button>
                        <Button
                          testID={`credential-delete-${credential().id}`}
                          onPress={() => {
                            void removeCredential(credential().id);
                          }}
                          class="rounded-(--radius) px-2 py-1 active:bg-muted"
                        >
                          <Text class="text-xs text-destructive">删除</Text>
                        </Button>
                      </View>
                    )}
                  </Each>
                </View>
              }
            >
              <Text class="text-sm text-muted-foreground">暂无平台模型服务凭据</Text>
            </If>
          </View>

          <Text class="text-xs text-muted-foreground">
            凭据只用于当前工作区的模型调用，保存后不会再次显示完整内容。
          </Text>
        </Scroll>
      </If>
          </View>
        </If>
      </View>
    </View>
  );
}
