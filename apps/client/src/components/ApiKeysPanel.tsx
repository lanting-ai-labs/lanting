import { Scroll, signal, Text, token, View } from "nsh";
import { AlertDialog, Button, Input } from "nsh/base";

import {
  connectGitHub,
  connectGitLab,
  createApiKey,
  deleteApiKey,
  disconnectGitHub,
  disconnectGitLab,
  getGitHubConnection,
  getGitLabConnection,
  listApiKeys,
} from "../api";
import type { GitHubConnection, GitLabConnection, Pat } from "../api";
import { describeError } from "../format";
import { ServiceAccountsPanel } from "./ServiceAccountsPanel";

const fieldStyle = {
  paddingHorizontal: 10,
  paddingVertical: 8,
  borderWidth: 1,
  borderColor: token("input"),
  borderRadius: 8,
};

export function ApiKeysPanel(props: { canManageWorkspaceKeys?: boolean } = {}) {
  const canManageWorkspaceKeys = (): boolean =>
    props.canManageWorkspaceKeys !== false;
  const keys = signal<Pat[]>([]);
  const name = signal("");
  const scopes = signal("");
  const createdToken = signal<string | null>(null);
  const message = signal<string | null>(null);
  const busy = signal(false);
  const githubConnection = signal<GitHubConnection>({ connected: false });
  const githubToken = signal("");
  const githubMessage = signal<string | null>(null);
  const githubBusy = signal(false);
  const gitlabConnection = signal<GitLabConnection>({ connected: false });
  const gitlabToken = signal("");
  const gitlabMessage = signal<string | null>(null);
  const gitlabBusy = signal(false);

  const load = async (): Promise<void> => {
    try {
      keys.set(await listApiKeys());
    } catch (error) {
      message.set(describeError(error));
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
    const value = githubToken().trim();
    if (!value) return;
    githubMessage.set(null);
    githubBusy.set(true);
    try {
      const connection = await connectGitHub(value);
      githubConnection.set(connection);
      githubToken.set("");
      githubMessage.set(`已连接 @${connection.login ?? "github"}`);
    } catch (error) {
      githubMessage.set(describeError(error));
    } finally {
      githubBusy.set(false);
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
    try {
      githubConnection.set(await disconnectGitHub());
      githubMessage.set("已断开 GitHub");
    } catch (error) {
      githubMessage.set(describeError(error));
    }
  };
  const loadGitLab = async (): Promise<void> => {
    try {
      gitlabConnection.set(await getGitLabConnection());
    } catch {
      gitlabConnection.set({ connected: false });
    }
  };
  const saveGitLab = async (): Promise<void> => {
    const value = gitlabToken().trim();
    if (!value) return;
    gitlabMessage.set(null);
    gitlabBusy.set(true);
    try {
      const connection = await connectGitLab(value);
      gitlabConnection.set(connection);
      gitlabToken.set("");
      gitlabMessage.set(`已连接 @${connection.login ?? "gitlab"}`);
    } catch (error) {
      gitlabMessage.set(describeError(error));
    } finally {
      gitlabBusy.set(false);
    }
  };
  const removeGitLab = async (): Promise<void> => {
    const result = await AlertDialog.show({
      closeOnBackdropPress: true,
      title: "断开 GitLab？",
      description: gitlabConnection().login ?? "",
      actions: [
        { id: "cancel", label: "取消", role: "cancel" },
        { id: "delete", label: "断开", role: "destructive" },
      ],
    });
    if (result.action !== "delete") return;
    try {
      gitlabConnection.set(await disconnectGitLab());
      gitlabMessage.set("已断开 GitLab");
    } catch (error) {
      gitlabMessage.set(describeError(error));
    }
  };

  const add = async (): Promise<void> => {
    const keyName = name().trim();
    if (!keyName) return;
    message.set(null);
    busy.set(true);
    try {
      const parsedScopes = scopes()
        .split(/[\s,]+/)
        .map((item) => item.trim())
        .filter(Boolean);
      const created = await createApiKey(keyName, parsedScopes);
      createdToken.set(created.token ?? null);
      keys.update((list) => [{ ...created, token: undefined }, ...list]);
      name.set("");
      scopes.set("");
    } catch (error) {
      message.set(describeError(error));
    } finally {
      busy.set(false);
    }
  };

  const revoke = async (key: Pat): Promise<void> => {
    const result = await AlertDialog.show({
      closeOnBackdropPress: true,
      title: "撤销 API 密钥？",
      description: `“${key.name}” 撤销后，使用该密钥的客户端会立即失去访问权限。`,
      actions: [
        { id: "cancel", label: "取消", role: "cancel" },
        { id: "delete", label: "撤销", role: "destructive" },
      ],
    });
    if (result.action !== "delete") return;
    message.set(null);
    try {
      await deleteApiKey(key.id);
      keys.update((list) =>
        list.map((item) =>
          item.id === key.id
            ? { ...item, revoked_at: new Date().toISOString(), token: undefined }
            : item,
        ),
      );
    } catch (error) {
      message.set(describeError(error));
    }
  };

  void load();
  void loadGitHub();
  void loadGitLab();

  return (
    <Scroll style={{ flex: 1 }} contentStyle={{ padding: 20, gap: 16 }}>
      <View class="gap-3 rounded-(--radius) border border-border bg-card p-4">
        <View class="flex-row items-center justify-between">
          <View>
            <Text class="text-sm font-semibold text-foreground">GitHub 授权</Text>
            <Text class="text-xs text-muted-foreground">用于 Coding Agent 访问仓库、Issue 与 Pull Request</Text>
          </View>
          <Button onPress={() => { void loadGitHub(); }} class="rounded-(--radius) border border-border px-3 py-1.5">
            <Text class="text-xs text-foreground">刷新</Text>
          </Button>
        </View>
        <If when={githubConnection().connected} else={
          <View class="gap-2">
            <Input testID="github-token-input" value={githubToken()} onChange={({ value }) => githubToken.set(value)} placeholder="GitHub Personal Access Token" masked style={fieldStyle} />
            <Button testID="github-connect" disabled={githubBusy() || !githubToken().trim()} onPress={() => { void saveGitHub(); }} class="items-center rounded-(--radius) bg-primary px-3 py-2.5">
              <Text class="text-sm text-primary-foreground">连接 GitHub</Text>
            </Button>
          </View>
        }>
          <View class="flex-row items-center gap-2 rounded-(--radius) bg-muted/50 p-3">
            <View class="flex-1">
              <Text testID="github-connected-account" class="text-sm text-foreground">@{githubConnection().login}</Text>
              <Text class="text-xs text-muted-foreground">{githubConnection().display_name || "GitHub 已授权"}</Text>
            </View>
            <Button testID="github-disconnect" onPress={() => { void removeGitHub(); }} class="px-3 py-1.5">
              <Text class="text-xs text-destructive">断开</Text>
            </Button>
          </View>
        </If>
        <If when={githubMessage()}>
          {(text) => <Text testID="github-message" class="text-xs text-muted-foreground">{text()}</Text>}
        </If>
      </View>

      <View class="gap-3 rounded-(--radius) border border-border bg-card p-4">
        <View class="flex-row items-center justify-between">
          <View>
            <Text class="text-sm font-semibold text-foreground">GitLab 授权</Text>
            <Text class="text-xs text-muted-foreground">用于访问代码仓库、Merge Request 与流水线</Text>
          </View>
          <Button onPress={() => { void loadGitLab(); }} class="rounded-(--radius) border border-border px-3 py-1.5">
            <Text class="text-xs text-foreground">刷新</Text>
          </Button>
        </View>
        <If when={gitlabConnection().connected} else={
          <View class="gap-2">
            <Input testID="gitlab-token-input" value={gitlabToken()} onChange={({ value }) => gitlabToken.set(value)} placeholder="GitLab Personal Access Token" masked style={fieldStyle} />
            <Button testID="gitlab-connect" disabled={gitlabBusy() || !gitlabToken().trim()} onPress={() => { void saveGitLab(); }} class="items-center rounded-(--radius) bg-primary px-3 py-2.5">
              <Text class="text-sm text-primary-foreground">连接 GitLab</Text>
            </Button>
          </View>
        }>
          <View class="flex-row items-center gap-2 rounded-(--radius) bg-muted/50 p-3">
            <View class="flex-1">
              <Text testID="gitlab-connected-account" class="text-sm text-foreground">@{gitlabConnection().login}</Text>
              <Text class="text-xs text-muted-foreground">{gitlabConnection().display_name || "GitLab 已授权"}</Text>
            </View>
            <Button testID="gitlab-disconnect" onPress={() => { void removeGitLab(); }} class="px-3 py-1.5">
              <Text class="text-xs text-destructive">断开</Text>
            </Button>
          </View>
        </If>
        <If when={gitlabMessage()}>
          {(text) => <Text testID="gitlab-message" class="text-xs text-muted-foreground">{text()}</Text>}
        </If>
      </View>

      <If when={canManageWorkspaceKeys()}>
      <View class="gap-2 rounded-(--radius) border border-border p-3">
        <Text class="text-sm font-medium text-foreground">创建个人访问密钥</Text>
        <Text class="text-xs text-muted-foreground">
          用于外部 MCP / API / SCIM 调用，明文只在创建时显示一次。
        </Text>
        <Input
          testID="api-key-name-input"
          value={name()}
          onChange={({ value }) => name.set(value)}
          placeholder="名称（如 ci-bot）"
          autoCapitalize="none"
          autoCorrect={false}
          style={fieldStyle}
        />
        <Input
          testID="api-key-scopes-input"
          value={scopes()}
          onChange={({ value }) => scopes.set(value)}
          placeholder="scopes（逗号分隔；SCIM 填写 scim）"
          autoCapitalize="none"
          autoCorrect={false}
          style={fieldStyle}
        />
        <Button
          testID="api-key-create"
          disabled={busy() || !name().trim()}
          onPress={() => {
            void add();
          }}
          class="items-center rounded-(--radius) bg-primary px-3 py-2 active:bg-primary/90 disabled:opacity-50"
        >
          <Text class="text-sm text-primary-foreground">创建密钥</Text>
        </Button>
        <If when={createdToken()}>
          {(token) => (
            <View class="gap-1 rounded-(--radius) bg-muted p-2">
              <Text class="text-xs text-muted-foreground">新密钥（仅显示一次）</Text>
              <Text testID="api-key-created-token" class="text-xs text-foreground">
                {token()}
              </Text>
            </View>
          )}
        </If>
        <If when={message()}>
          {(text) => (
            <Text testID="api-key-error" class="text-xs text-destructive">
              {text()}
            </Text>
          )}
        </If>
      </View>
      </If>

      <If when={canManageWorkspaceKeys()}>
      <View class="gap-2">
        <Text class="text-sm font-medium text-foreground">已有密钥</Text>
        <Each of={keys()} key={(key) => key.id}>
          {(key) => (
            <View
              testID={`api-key-row-${key().id}`}
              class="flex-row items-center gap-2 rounded-(--radius) border border-border p-2"
            >
              <View class="flex-1">
                <Text class="text-sm text-foreground">{key().name}</Text>
                <Text class="text-xs text-muted-foreground">
                  {key().scopes.length > 0 ? key().scopes.join(", ") : "默认权限"}
                  {key().revoked_at ? " · 已撤销" : ""}
                </Text>
              </View>
              <If when={!key().revoked_at}>
                <Button
                  testID={`api-key-revoke-${key().id}`}
                  onPress={() => {
                    void revoke(key());
                  }}
                  class="rounded-(--radius) px-2 py-1 active:bg-muted"
                >
                  <Text class="text-xs text-destructive">撤销</Text>
                </Button>
              </If>
            </View>
          )}
        </Each>
      </View>
      </If>

      <If when={canManageWorkspaceKeys()}>
        <ServiceAccountsPanel />
      </If>
    </Scroll>
  );
}
