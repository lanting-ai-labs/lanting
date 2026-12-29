import { Scroll, signal, Text, View } from "nsh";
import type { Accessor } from "nsh";
import { AlertDialog, Button, Input } from "nsh/base";

import {
  createCredential,
  deleteCredential,
  listCredentials,
} from "../api";
import type { Credential } from "../api";
import {
  beginOidcLogin,
  beginSamlLogin,
  getOidcConfig,
  samlLoginAvailable,
  saveOidcConfig,
} from "../auth";
import { describeError } from "../format";
import { ComputerPanel } from "./ComputerPanel";
import { AgentsPanel } from "./AgentsPanel";
import { ApiKeysPanel } from "./ApiKeysPanel";
import { AuditPanel } from "./AuditPanel";
import { FileLibraryPanel } from "./FileLibraryPanel";
import { IntegrationsPanel } from "./IntegrationsPanel";
import { KnowledgePanel } from "./KnowledgePanel";
import { ImportPanel } from "./ImportPanel";
import { MemoryPanel } from "./MemoryPanel";
import { MediaPanel } from "./MediaPanel";
import { PolicyPanel } from "./PolicyPanel";
import { ProfilePanel } from "./ProfilePanel";
import { TasksPanel } from "./TasksPanel";
import { UsagePanel } from "./UsagePanel";
import { WorkspacePanel } from "./WorkspacePanel";
import type { StoredAccount } from "../vault";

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
  | "tasks"
  | "integrations"
  | "policy"
  | "workspace"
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
  onClose?: () => void;
  accounts?: Accessor<StoredAccount[]>;
  activeAccountId?: Accessor<string | null>;
  onSwitchAccount?: (userId: string) => void;
  onAddAccount?: () => void;
}

const fieldStyle = {
  paddingHorizontal: 10,
  paddingVertical: 8,
  borderWidth: 1,
  borderColor: "#d0d7de",
  borderRadius: 8,
};

export function SettingsPanel(props: SettingsPanelProps) {
  const credentials = signal<Credential[]>([]);
  const provider = signal("openai");
  const label = signal("");
  const apiKey = signal("");
  const message = signal<string | null>(null);
  const busy = signal(false);
  const tab = signal<SettingsTab>(props.initialTab ?? "credentials");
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

  const addCredential = async (): Promise<void> => {
    const providerValue = provider().trim();
    const keyValue = apiKey().trim();
    if (!providerValue || !keyValue) {
      message.set("请填写 provider 和 API key");
      return;
    }
    message.set(null);
    busy.set(true);
    try {
      const created = await createCredential({
        provider: providerValue,
        label: label().trim() || undefined,
        api_key: keyValue,
      });
      credentials.update((list) => [...list, created]);
      apiKey.set("");
      label.set("");
    } catch (error) {
      message.set(describeError(error));
    } finally {
      busy.set(false);
    }
  };

  const removeCredential = async (id: string): Promise<void> => {
    const result = await AlertDialog.show({
      title: "删除凭据？",
      description: "删除后需要重新录入 API key。",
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
  void loadOidc();

  return (
    <View style={{ flex: 1 }}>
      <View class="flex-row items-center justify-between border-b border-border px-3 py-2">
        <Text class="text-base font-semibold text-foreground">设置</Text>
        <If when={props.onClose}>
          <Button
            testID="settings-close"
            onPress={() => props.onClose?.()}
            class="rounded-(--radius) border border-border px-2 py-1 active:bg-muted"
          >
            <Text class="text-sm text-foreground">关闭</Text>
          </Button>
        </If>
      </View>

      <View class="flex-row flex-wrap items-center gap-1 border-b border-border px-3 py-2">
        <Button
          testID="settings-tab-profile"
          onPress={() => tab.set("profile")}
          class={
            tab() === "profile"
              ? "rounded-(--radius) bg-primary/10 px-2 py-1 active:bg-primary/20"
              : "rounded-(--radius) px-2 py-1 active:bg-muted"
          }
        >
          <Text class="text-sm text-foreground">个人</Text>
        </Button>
        <Button
          testID="settings-tab-credentials"
          onPress={() => tab.set("credentials")}
          class={
            tab() === "credentials"
              ? "rounded-(--radius) bg-primary/10 px-2 py-1 active:bg-primary/20"
              : "rounded-(--radius) px-2 py-1 active:bg-muted"
          }
        >
          <Text class="text-sm text-foreground">凭据</Text>
        </Button>
        <If when={props.canImport ?? true}>
          <Button
            testID="settings-tab-import"
            onPress={() => tab.set("import")}
            class={
              tab() === "import"
                ? "rounded-(--radius) bg-primary/10 px-2 py-1 active:bg-primary/20"
                : "rounded-(--radius) px-2 py-1 active:bg-muted"
            }
          >
            <Text class="text-sm text-foreground">导入</Text>
          </Button>
        </If>
        <Button
          testID="settings-tab-workspace"
          onPress={() => tab.set("workspace")}
          class={
            tab() === "workspace"
              ? "rounded-(--radius) bg-primary/10 px-2 py-1 active:bg-primary/20"
              : "rounded-(--radius) px-2 py-1 active:bg-muted"
          }
        >
          <Text class="text-sm text-foreground">团队</Text>
        </Button>
        <If when={props.canManageCredentials}>
          <Button
            testID="settings-tab-api-keys"
            onPress={() => tab.set("apiKeys")}
            class={
              tab() === "apiKeys"
                ? "rounded-(--radius) bg-primary/10 px-2 py-1 active:bg-primary/20"
                : "rounded-(--radius) px-2 py-1 active:bg-muted"
            }
          >
            <Text class="text-sm text-foreground">API 密钥</Text>
          </Button>
        </If>
        <Button
          testID="settings-tab-knowledge"
          onPress={() => tab.set("knowledge")}
          class={
            tab() === "knowledge"
              ? "rounded-(--radius) bg-primary/10 px-2 py-1 active:bg-primary/20"
              : "rounded-(--radius) px-2 py-1 active:bg-muted"
          }
        >
          <Text class="text-sm text-foreground">知识库</Text>
        </Button>
        <Button
          testID="settings-tab-media"
          onPress={() => tab.set("media")}
          class={
            tab() === "media"
              ? "rounded-(--radius) bg-primary/10 px-2 py-1 active:bg-primary/20"
              : "rounded-(--radius) px-2 py-1 active:bg-muted"
          }
        >
          <Text class="text-sm text-foreground">媒体库</Text>
        </Button>
        <Button
          testID="settings-tab-files"
          onPress={() => tab.set("files")}
          class={
            tab() === "files"
              ? "rounded-(--radius) bg-primary/10 px-2 py-1 active:bg-primary/20"
              : "rounded-(--radius) px-2 py-1 active:bg-muted"
          }
        >
          <Text class="text-sm text-foreground">文件库</Text>
        </Button>
        <Button
          testID="settings-tab-usage"
          onPress={() => tab.set("usage")}
          class={
            tab() === "usage"
              ? "rounded-(--radius) bg-primary/10 px-2 py-1 active:bg-primary/20"
              : "rounded-(--radius) px-2 py-1 active:bg-muted"
          }
        >
          <Text class="text-sm text-foreground">用量</Text>
        </Button>
        <If when={props.experimental ?? true}>
          <Button
            testID="settings-tab-computers"
            onPress={() => tab.set("computers")}
            class={
              tab() === "computers"
                ? "rounded-(--radius) bg-primary/10 px-2 py-1 active:bg-primary/20"
                : "rounded-(--radius) px-2 py-1 active:bg-muted"
            }
          >
            <Text class="text-sm text-foreground">云电脑</Text>
          </Button>
        </If>
        <Button
          testID="settings-tab-memories"
          onPress={() => tab.set("memories")}
          class={
            tab() === "memories"
              ? "rounded-(--radius) bg-primary/10 px-2 py-1 active:bg-primary/20"
              : "rounded-(--radius) px-2 py-1 active:bg-muted"
          }
        >
          <Text class="text-sm text-foreground">记忆</Text>
        </Button>
        <Button
          testID="settings-tab-tasks"
          onPress={() => tab.set("tasks")}
          class={
            tab() === "tasks"
              ? "rounded-(--radius) bg-primary/10 px-2 py-1 active:bg-primary/20"
              : "rounded-(--radius) px-2 py-1 active:bg-muted"
          }
        >
          <Text class="text-sm text-foreground">定时任务</Text>
        </Button>
        <If when={props.experimental ?? true}>
          <Button
            testID="settings-tab-agents"
            onPress={() => tab.set("agents")}
            class={
              tab() === "agents"
                ? "rounded-(--radius) bg-primary/10 px-2 py-1 active:bg-primary/20"
                : "rounded-(--radius) px-2 py-1 active:bg-muted"
            }
          >
            <Text class="text-sm text-foreground">Agents</Text>
          </Button>
        </If>
        <Button
          testID="settings-tab-integrations"
          onPress={() => tab.set("integrations")}
          class={
            tab() === "integrations"
              ? "rounded-(--radius) bg-primary/10 px-2 py-1 active:bg-primary/20"
              : "rounded-(--radius) px-2 py-1 active:bg-muted"
          }
        >
          <Text class="text-sm text-foreground">工具</Text>
        </Button>
        <Button
          testID="settings-tab-policy"
          onPress={() => tab.set("policy")}
          class={
            tab() === "policy"
              ? "rounded-(--radius) bg-primary/10 px-2 py-1 active:bg-primary/20"
              : "rounded-(--radius) px-2 py-1 active:bg-muted"
          }
        >
          <Text class="text-sm text-foreground">策略</Text>
        </Button>
        <If when={props.canReadAudit}>
          <Button
            testID="settings-tab-audit"
            onPress={() => tab.set("audit")}
            class={
              tab() === "audit"
                ? "rounded-(--radius) bg-primary/10 px-2 py-1 active:bg-primary/20"
                : "rounded-(--radius) px-2 py-1 active:bg-muted"
            }
          >
            <Text class="text-sm text-foreground">审计</Text>
          </Button>
        </If>
      </View>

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
        <Scroll style={{ flex: 1 }} contentStyle={{ padding: 12 }}>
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
      <If when={tab() === "tasks"}>
        <TasksPanel />
      </If>
      <If when={(props.experimental ?? true) && tab() === "agents"}>
        <AgentsPanel />
      </If>
      <If when={tab() === "integrations"}>
        <IntegrationsPanel />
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
      <If when={props.canManageCredentials && tab() === "apiKeys"}>
        <ApiKeysPanel />
      </If>
      <If when={props.canReadAudit && tab() === "audit"}>
        <AuditPanel />
      </If>

      <If when={tab() === "credentials"}>
        <Scroll style={{ flex: 1 }} contentStyle={{ padding: 12, gap: 12 }}>
          <View class="gap-1">
            <Text class="text-sm font-medium text-foreground">模型</Text>
            <Text class="text-xs text-muted-foreground">
              模型目录来自 GET /models，创建 run 时随请求发送。
            </Text>
          </View>

          <If when={samlAvailable()}>
            <View class="gap-2 rounded-(--radius) border border-border p-3">
              <Text class="text-sm font-medium text-foreground">企业单点登录</Text>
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
            </View>
          </If>

          <View class="gap-2 rounded-(--radius) border border-border p-3">
            <Text class="text-sm font-medium text-foreground">OIDC 登录</Text>
            <Input
              testID="oidc-issuer"
              value={oidcIssuer()}
              onChange={({ value }) => oidcIssuer.set(value)}
              placeholder="issuer"
              autoCapitalize="none"
              autoCorrect={false}
              style={fieldStyle}
            />
            <Input
              testID="oidc-client-id"
              value={oidcClientId()}
              onChange={({ value }) => oidcClientId.set(value)}
              placeholder="client_id"
              autoCapitalize="none"
              autoCorrect={false}
              style={fieldStyle}
            />
            <Input
              testID="oidc-redirect-uri"
              value={oidcRedirectUri()}
              onChange={({ value }) => oidcRedirectUri.set(value)}
              placeholder="http://127.0.0.1/callback"
              autoCapitalize="none"
              autoCorrect={false}
              style={fieldStyle}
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
          </View>

          <View class="gap-2 rounded-(--radius) border border-border p-3">
            <Text class="text-sm font-medium text-foreground">BYOK 凭据</Text>
            <If when={message()}>
              {(text) => (
                <View class="rounded-(--radius) border border-destructive/30 bg-destructive/10 px-2 py-1.5">
                  <Text class="text-xs text-destructive">{text()}</Text>
                </View>
              )}
            </If>
            <Input
              testID="credential-provider"
              value={provider()}
              onChange={({ value }) => provider.set(value)}
              placeholder="provider（如 openai）"
              autoCapitalize="none"
              autoCorrect={false}
              style={fieldStyle}
            />
            <Input
              testID="credential-label"
              value={label()}
              onChange={({ value }) => label.set(value)}
              placeholder="标签（可选）"
              style={fieldStyle}
            />
            <Input
              testID="credential-key"
              value={apiKey()}
              onChange={({ value }) => apiKey.set(value)}
              placeholder="API key"
              masked
              autoCapitalize="none"
              autoCorrect={false}
              style={fieldStyle}
            />
            <Button
              testID="credential-add"
              onPress={() => {
                void addCredential();
              }}
              disabled={busy()}
              class="items-center rounded-(--radius) bg-primary px-3 py-2 active:bg-primary/90 disabled:opacity-50"
            >
              <Text class="text-sm text-primary-foreground">保存凭据</Text>
            </Button>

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
              <Text class="text-sm text-muted-foreground">暂无凭据</Text>
            </If>
          </View>

          <Text class="text-xs text-muted-foreground">
            服务端未配置主密钥时，保存凭据会返回 503 byok_disabled，并在上方显示错误。
          </Text>
        </Scroll>
      </If>
    </View>
  );
}
