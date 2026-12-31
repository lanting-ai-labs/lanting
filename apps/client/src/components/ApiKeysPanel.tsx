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

type GitProvider = "github" | "gitlab";

const GIT_PROVIDER_DEFAULTS: Record<GitProvider, string> = {
  github: "https://github.com",
  gitlab: "https://gitlab.com",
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
  const gitlabConnection = signal<GitLabConnection>({ connected: false });
  const gitProvider = signal<GitProvider>("github");
  const gitBaseUrl = signal(GIT_PROVIDER_DEFAULTS.github);
  const gitToken = signal("");
  const gitMessage = signal<string | null>(null);
  const gitBusy = signal(false);
  const gitEditing = signal(false);

  const load = async (): Promise<void> => {
    try {
      keys.set(await listApiKeys());
    } catch (error) {
      message.set(describeError(error));
    }
  };
  const loadGitConnections = async (): Promise<void> => {
    await Promise.all([
      getGitHubConnection()
        .then((connection) => githubConnection.set(connection))
        .catch(() => githubConnection.set({ connected: false })),
      getGitLabConnection()
        .then((connection) => gitlabConnection.set(connection))
        .catch(() => gitlabConnection.set({ connected: false })),
    ]);
  };
  const selectGitProvider = (provider: GitProvider): void => {
    gitProvider.set(provider);
    gitBaseUrl.set(GIT_PROVIDER_DEFAULTS[provider]);
    gitToken.set("");
    gitMessage.set(null);
    gitEditing.set(false);
  };
  const selectedGitConnected = (): boolean =>
    gitProvider() === "github"
      ? githubConnection().connected
      : gitlabConnection().connected;
  const saveGitConnection = async (): Promise<void> => {
    const value = gitToken().trim();
    const baseUrl = gitBaseUrl().trim();
    if (!value || !baseUrl) {
      gitMessage.set("请填写服务 URL 和 Token");
      return;
    }
    gitMessage.set(null);
    gitBusy.set(true);
    try {
      if (gitProvider() === "github") {
        const connection = await connectGitHub(value, baseUrl);
        githubConnection.set(connection);
        gitMessage.set(`已连接 @${connection.login ?? "github"}`);
      } else {
        const connection = await connectGitLab(value, baseUrl);
        gitlabConnection.set(connection);
        gitMessage.set(`已连接 @${connection.login ?? "gitlab"}`);
      }
      gitToken.set("");
      gitEditing.set(false);
    } catch (error) {
      gitMessage.set(describeError(error));
    } finally {
      gitBusy.set(false);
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
      gitEditing.set(false);
      gitMessage.set("已断开 GitHub");
    } catch (error) {
      gitMessage.set(describeError(error));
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
      gitEditing.set(false);
      gitMessage.set("已断开 GitLab");
    } catch (error) {
      gitMessage.set(describeError(error));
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
  void loadGitConnections();

  return (
    <Scroll style={{ flex: 1 }} contentStyle={{ padding: 20, gap: 16 }}>
      <View class="gap-3 rounded-(--radius) border border-border bg-card p-4">
        <View class="flex-row items-center justify-between">
          <View>
            <Text class="text-sm font-semibold text-foreground">代码仓库授权</Text>
            <Text class="text-xs text-muted-foreground">
              通过服务 URL 和 Token 连接 GitHub 或 GitLab
            </Text>
          </View>
          <Button onPress={() => { void loadGitConnections(); }} class="rounded-(--radius) border border-border px-3 py-1.5">
            <Text class="text-xs text-foreground">刷新</Text>
          </Button>
        </View>

        <If when={githubConnection().connected || gitlabConnection().connected}>
          <View class="gap-2">
            <If when={githubConnection().connected}>
              <View class="flex-row items-center gap-2 rounded-(--radius) bg-muted/50 p-3">
                <View class="flex-1">
                  <Text class="text-xs font-medium text-foreground">GitHub</Text>
                  <Text testID="github-connected-account" class="text-sm text-foreground">
                    @{githubConnection().login}
                  </Text>
                  <Text class="text-xs text-muted-foreground" style={{ numberOfLines: 1 }}>
                    {githubConnection().base_url || "https://api.github.com"}
                  </Text>
                </View>
                <Button
                  testID="github-replace"
                  onPress={() => {
                    gitProvider.set("github");
                    gitBaseUrl.set(
                      githubConnection().base_url || "https://github.com",
                    );
                    gitEditing.set(true);
                  }}
                  class="px-2 py-1.5"
                >
                  <Text class="text-xs text-primary">更新</Text>
                </Button>
                <Button testID="github-disconnect" onPress={() => { void removeGitHub(); }} class="px-2 py-1.5">
                  <Text class="text-xs text-destructive">断开</Text>
                </Button>
              </View>
            </If>
            <If when={gitlabConnection().connected}>
              <View class="flex-row items-center gap-2 rounded-(--radius) bg-muted/50 p-3">
                <View class="flex-1">
                  <Text class="text-xs font-medium text-foreground">GitLab</Text>
                  <Text testID="gitlab-connected-account" class="text-sm text-foreground">
                    @{gitlabConnection().login}
                  </Text>
                  <Text class="text-xs text-muted-foreground" style={{ numberOfLines: 1 }}>
                    {gitlabConnection().base_url || "https://gitlab.com/api/v4"}
                  </Text>
                </View>
                <Button
                  testID="gitlab-replace"
                  onPress={() => {
                    gitProvider.set("gitlab");
                    gitBaseUrl.set(
                      gitlabConnection().base_url ||
                        "https://gitlab.com",
                    );
                    gitEditing.set(true);
                  }}
                  class="px-2 py-1.5"
                >
                  <Text class="text-xs text-primary">更新</Text>
                </Button>
                <Button testID="gitlab-disconnect" onPress={() => { void removeGitLab(); }} class="px-2 py-1.5">
                  <Text class="text-xs text-destructive">断开</Text>
                </Button>
              </View>
            </If>
          </View>
        </If>

        <View class="gap-2">
          <Text class="text-xs font-medium text-foreground">
            {selectedGitConnected() && !gitEditing() ? "已连接" : "添加或替换授权"}
          </Text>
          <If when={!selectedGitConnected() || gitEditing()}>
            <View class="flex-row gap-1.5">
              <Button
                testID="git-provider-github"
                onPress={() => selectGitProvider("github")}
                class={
                  gitProvider() === "github"
                    ? "rounded-(--radius) bg-primary px-3 py-1.5"
                    : "rounded-(--radius) border border-border px-3 py-1.5"
                }
              >
                <Text
                  class={
                    gitProvider() === "github"
                      ? "text-xs text-primary-foreground"
                      : "text-xs text-foreground"
                  }
                >
                  GitHub
                </Text>
              </Button>
              <Button
                testID="git-provider-gitlab"
                onPress={() => selectGitProvider("gitlab")}
                class={
                  gitProvider() === "gitlab"
                    ? "rounded-(--radius) bg-primary px-3 py-1.5"
                    : "rounded-(--radius) border border-border px-3 py-1.5"
                }
              >
                <Text
                  class={
                    gitProvider() === "gitlab"
                      ? "text-xs text-primary-foreground"
                      : "text-xs text-foreground"
                  }
                >
                  GitLab
                </Text>
              </Button>
            </View>
            <Input
              testID="git-base-url-input"
              value={gitBaseUrl()}
              onChange={({ value }) => gitBaseUrl.set(value)}
              placeholder={
                gitProvider() === "github"
                  ? "https://github.com"
                  : "https://gitlab.com"
              }
              autoCapitalize="none"
              autoCorrect={false}
              style={fieldStyle}
            />
            <Input
              testID={`${gitProvider()}-token-input`}
              value={gitToken()}
              onChange={({ value }) => gitToken.set(value)}
              placeholder={
                gitProvider() === "github"
                  ? "GitHub Personal Access Token"
                  : "GitLab Personal Access Token"
              }
              masked
              style={fieldStyle}
            />
            <Button
              testID={`${gitProvider()}-connect`}
              disabled={gitBusy() || !gitToken().trim() || !gitBaseUrl().trim()}
              onPress={() => { void saveGitConnection(); }}
              class="items-center rounded-(--radius) bg-primary px-3 py-2 active:bg-primary/90 disabled:opacity-50"
            >
              <Text class="text-sm text-primary-foreground">
                {gitBusy() ? "验证中…" : "验证并连接"}
              </Text>
            </Button>
          </If>
        </View>

        <If when={gitMessage()}>
          {(text) => <Text testID="git-auth-message" class="text-xs text-muted-foreground">{text()}</Text>}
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
