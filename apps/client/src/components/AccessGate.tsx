import { Scroll, signal, Storage, Text, token, View } from "nsh";
import { Button, Input, Select } from "nsh/base";
import type { SelectItem } from "nsh/base";

import {
  changePassword,
  clearToken,
  completeInitialSetup,
  getAuthConfig,
  getMe,
  listModels,
  passwordLogin,
  readToken,
  writeToken,
} from "../api";
import type { AuthConfig, Me, ModelInfo } from "../api";
import { beginOidcLogin, beginSamlLogin } from "../auth";
import {
  TOKEN_EXPIRES_AT_STORAGE_KEY,
  apiBaseUrl,
  isNativeDesktop,
  loadClientConfig,
} from "../config";
import { describeError } from "../format";
import { ServerPanel } from "./ServerPanel";

export interface AccessGateProps {
  onAuthenticated: () => void | Promise<void>;
}

type GatePhase = "loading" | "server" | "login" | "change" | "setup";

const fieldStyle = () => ({
  paddingHorizontal: 12,
  paddingVertical: 10,
  borderWidth: 1,
  borderColor: token("input"),
  borderRadius: 10,
});

export function AccessGate(props: AccessGateProps) {
  const phase = signal<GatePhase>("loading");
  const authConfig = signal<AuthConfig | null>(null);
  const message = signal<string | null>(null);
  const error = signal<string | null>(null);
  const busy = signal(false);

  const email = signal("");
  const password = signal("");
  const devToken = signal("");
  const currentPassword = signal("");
  const newPassword = signal("");
  const confirmPassword = signal("");

  const workspaceName = signal("");
  const workspaceDescription = signal("");
  const workspaceInstructions = signal("");
  const defaultModel = signal("");
  const models = signal<ModelInfo[]>([]);

  const modelItems = (): SelectItem[] =>
    models().map((model) => ({
      value: `${model.provider}:${model.id}`,
      title: model.display_name,
      group: model.provider,
    }));

  const loadSetupModels = async (): Promise<void> => {
    try {
      const rows = await listModels();
      models.set(rows);
      if (!defaultModel() && rows[0]) {
        defaultModel.set(`${rows[0].provider}:${rows[0].id}`);
      }
    } catch (err) {
      error.set(describeError(err));
    }
  };

  const routeAfterProfile = async (profile: Me): Promise<void> => {
    if (profile.must_change_password) {
      phase.set("change");
      return;
    }
    if (profile.setup_completed === false) {
      if (!workspaceName()) {
        const root =
          profile.memberships.find((item) => !item.parent_space_id) ??
          profile.memberships[0];
        workspaceName.set(root?.space_name ?? "Lanting");
      }
      await loadSetupModels();
      phase.set("setup");
      return;
    }
    phase.set("loading");
    await props.onAuthenticated();
  };

  const checkSession = async (): Promise<void> => {
    const tokenValue = await readToken();
    if (!tokenValue) {
      phase.set("login");
      return;
    }
    try {
      const profile = await getMe();
      await routeAfterProfile(profile);
    } catch (err) {
      const apiError = err as { status?: number; code?: string } | null;
      if (
        apiError &&
        (apiError.status === 401 || apiError.code === "ERR_NO_TOKEN")
      ) {
        await clearToken();
        phase.set("login");
        return;
      }
      error.set(describeError(err));
      phase.set("login");
    }
  };

  const bootstrap = async (): Promise<void> => {
    phase.set("loading");
    error.set(null);
    message.set(null);
    await loadClientConfig();
    try {
      const config = await getAuthConfig();
      authConfig.set(config);
      await checkSession();
    } catch (err) {
      if (isNativeDesktop()) {
        phase.set("server");
        error.set("无法连接服务端，请先配置服务端地址");
      } else {
        phase.set("login");
        error.set(describeError(err));
      }
    }
  };
  void bootstrap();

  const handleServerSaved = async (): Promise<void> => {
    await clearToken();
    message.set("服务端配置已保存，请登录");
    await bootstrap();
  };

  const loginWithPassword = async (): Promise<void> => {
    const targetEmail = email().trim();
    if (!targetEmail || !password()) {
      error.set("请输入邮箱和密码");
      return;
    }
    error.set(null);
    message.set(null);
    busy.set(true);
    try {
      const result = await passwordLogin(targetEmail, password());
      await writeToken(result.access_token);
      if (result.expires_in > 0) {
        await Storage.setItem(
          TOKEN_EXPIRES_AT_STORAGE_KEY,
          String(Date.now() + result.expires_in * 1000),
        );
      }
      password.set("");
      await checkSession();
    } catch (err) {
      error.set(describeError(err));
    } finally {
      busy.set(false);
    }
  };

  const loginWithDevToken = async (): Promise<void> => {
    const value = devToken().trim();
    if (!value) {
      error.set("请输入开发令牌");
      return;
    }
    error.set(null);
    busy.set(true);
    try {
      await writeToken(value);
      devToken.set("");
      await checkSession();
    } catch (err) {
      await clearToken();
      error.set(describeError(err));
    } finally {
      busy.set(false);
    }
  };

  const loginWithOidc = async (): Promise<void> => {
    error.set(null);
    busy.set(true);
    try {
      await beginOidcLogin();
      await checkSession();
    } catch (err) {
      error.set(describeError(err));
    } finally {
      busy.set(false);
    }
  };

  const loginWithSaml = async (): Promise<void> => {
    error.set(null);
    busy.set(true);
    try {
      await beginSamlLogin();
      await checkSession();
    } catch (err) {
      error.set(describeError(err));
    } finally {
      busy.set(false);
    }
  };

  const submitPasswordChange = async (): Promise<void> => {
    if (newPassword().length < 12) {
      error.set("新密码至少需要 12 个字符");
      return;
    }
    if (newPassword() !== confirmPassword()) {
      error.set("两次输入的新密码不一致");
      return;
    }
    error.set(null);
    busy.set(true);
    try {
      await changePassword(currentPassword(), newPassword());
      currentPassword.set("");
      newPassword.set("");
      confirmPassword.set("");
      message.set("密码已更新");
      await routeAfterProfile(await getMe());
    } catch (err) {
      error.set(describeError(err));
    } finally {
      busy.set(false);
    }
  };

  const submitSetup = async (): Promise<void> => {
    if (!workspaceName().trim()) {
      error.set("请输入工作区名称");
      return;
    }
    error.set(null);
    busy.set(true);
    try {
      const model = defaultModel();
      await completeInitialSetup({
        workspace_name: workspaceName().trim(),
        description: workspaceDescription().trim() || undefined,
        default_model: model || undefined,
        workspace_instructions: workspaceInstructions().trim() || undefined,
      });
      message.set("初始化完成");
      phase.set("loading");
      await props.onAuthenticated();
    } catch (err) {
      error.set(describeError(err));
    } finally {
      busy.set(false);
    }
  };

  const phaseLabel = (): string => {
    switch (phase()) {
      case "server":
        return "连接服务端";
      case "change":
        return "首次登录 · 修改初始密码";
      case "setup":
        return "首次登录 · 初始化工作区";
      default:
        return "登录工作区";
    }
  };

  return (
    <View class="flex-1 bg-background">
      <If when={phase() === "loading"}>
        <View class="flex-1 items-center justify-center bg-background">
          <Text class="text-sm text-muted-foreground">正在连接 Lanting…</Text>
        </View>
      </If>

      <If when={phase() !== "loading"}>
        <View class="flex-1 items-center justify-center bg-background p-6">
          <Scroll
            style={{ width: "100%", maxWidth: 520 }}
            contentStyle={{ padding: 4 }}
          >
            <View
              testID="auth-gate"
              class="gap-4 rounded-2xl border border-border bg-background p-6 shadow-sm"
            >
              <View class="items-center gap-1">
                <Text class="text-xl font-semibold text-foreground">Lanting</Text>
                <Text class="text-xs text-muted-foreground">{phaseLabel()}</Text>
              </View>

              <If when={phase() === "server"}>
                <ServerPanel onSaved={handleServerSaved} />
              </If>

              <If when={phase() === "change"}>
                <View class="gap-3">
                  <Text class="text-xs text-muted-foreground">
                    当前使用的是自部署初始管理员密码，请先设置新密码。
                  </Text>
                  <Input
                    testID="auth-current-password"
                    value={currentPassword()}
                    masked
                    autoComplete="current-password"
                    onChange={({ value }) => currentPassword.set(value)}
                    placeholder="当前密码"
                    style={fieldStyle()}
                  />
                  <Input
                    testID="auth-new-password"
                    value={newPassword()}
                    masked
                    autoComplete="new-password"
                    onChange={({ value }) => newPassword.set(value)}
                    placeholder="新密码（至少 12 个字符）"
                    style={fieldStyle()}
                  />
                  <Input
                    testID="auth-confirm-password"
                    value={confirmPassword()}
                    masked
                    autoComplete="new-password"
                    onChange={({ value }) => confirmPassword.set(value)}
                    placeholder="确认新密码"
                    style={fieldStyle()}
                  />
                  <Button
                    testID="auth-change-password"
                    disabled={busy()}
                    onPress={() => {
                      void submitPasswordChange();
                    }}
                    class="rounded-(--radius) bg-primary px-4 py-2.5 active:bg-primary/90"
                  >
                    <Text class="text-sm text-primary-foreground">保存新密码</Text>
                  </Button>
                </View>
              </If>

              <If when={phase() === "setup"}>
                <View class="gap-3">
                  <Text class="text-xs text-muted-foreground">
                    设置工作区基础信息与默认模型，完成后即可开始使用。
                  </Text>
                  <Input
                    testID="setup-workspace-name"
                    value={workspaceName()}
                    onChange={({ value }) => workspaceName.set(value)}
                    placeholder="工作区名称"
                    style={fieldStyle()}
                  />
                  <Input
                    testID="setup-workspace-description"
                    value={workspaceDescription()}
                    onChange={({ value }) => workspaceDescription.set(value)}
                    placeholder="简介（可选）"
                    style={fieldStyle()}
                  />
                  <If
                    when={models().length > 0}
                    else={
                      <Text class="text-xs text-muted-foreground">
                        服务端未下发可用模型
                      </Text>
                    }
                  >
                    <Select
                      testID="setup-default-model"
                      items={modelItems()}
                      value={defaultModel()}
                      onChange={({ value }) => {
                        if (typeof value === "string") defaultModel.set(value);
                      }}
                      accessibilityLabel="默认模型"
                      popupClass="rounded-xl border border-border bg-popover p-1.5 shadow-lg"
                      backdropClass="bg-black/30"
                      itemClass="rounded-lg px-2.5 py-2 text-sm text-popover-foreground"
                    />
                  </If>
                  <Input
                    testID="setup-workspace-instructions"
                    value={workspaceInstructions()}
                    onChange={({ value }) => workspaceInstructions.set(value)}
                    placeholder="工作区指令（可选）"
                    style={fieldStyle()}
                  />
                  <Button
                    testID="setup-submit"
                    disabled={busy() || !workspaceName().trim()}
                    onPress={() => {
                      void submitSetup();
                    }}
                    class="rounded-(--radius) bg-primary px-4 py-2.5 active:bg-primary/90"
                  >
                    <Text class="text-sm text-primary-foreground">完成初始化</Text>
                  </Button>
                </View>
              </If>

              <If
                when={
                  phase() === "login" && authConfig()?.mode === "password"
                }
              >
                <View class="gap-3">
                  <Input
                    testID="auth-email"
                    value={email()}
                    autoComplete="username"
                    autoCapitalize="none"
                    autoCorrect={false}
                    onChange={({ value }) => email.set(value)}
                    placeholder="管理员邮箱"
                    style={fieldStyle()}
                  />
                  <Input
                    testID="auth-password"
                    value={password()}
                    masked
                    autoComplete="current-password"
                    onChange={({ value }) => password.set(value)}
                    onSubmit={() => {
                      void loginWithPassword();
                    }}
                    placeholder="密码"
                    style={fieldStyle()}
                  />
                  <Button
                    testID="auth-login"
                    disabled={busy() || !email().trim() || !password()}
                    onPress={() => {
                      void loginWithPassword();
                    }}
                    class="rounded-(--radius) bg-primary px-4 py-2.5 active:bg-primary/90"
                  >
                    <Text class="text-sm text-primary-foreground">登录</Text>
                  </Button>
                </View>
              </If>

              <If when={phase() === "login" && authConfig()?.mode === "oidc"}>
                <Button
                  testID="auth-oidc-login"
                  disabled={busy()}
                  onPress={() => {
                    void loginWithOidc();
                  }}
                  class="rounded-(--radius) bg-primary px-4 py-2.5 active:bg-primary/90"
                >
                  <Text class="text-sm text-primary-foreground">使用 OIDC 登录</Text>
                </Button>
              </If>

              <If when={phase() === "login" && authConfig()?.mode === "saml"}>
                <Button
                  testID="auth-saml-login"
                  disabled={busy()}
                  onPress={() => {
                    void loginWithSaml();
                  }}
                  class="rounded-(--radius) bg-primary px-4 py-2.5 active:bg-primary/90"
                >
                  <Text class="text-sm text-primary-foreground">
                    使用 SAML SSO 登录
                  </Text>
                </Button>
              </If>

              <If when={phase() === "login" && authConfig()?.mode === "dev"}>
                <View class="gap-3">
                  <Text class="text-xs text-muted-foreground">
                    当前服务端使用开发令牌认证。
                  </Text>
                  <Input
                    testID="auth-dev-token"
                    value={devToken()}
                    masked
                    autoCapitalize="none"
                    autoCorrect={false}
                    onChange={({ value }) => devToken.set(value)}
                    onSubmit={() => {
                      void loginWithDevToken();
                    }}
                    placeholder="开发令牌"
                    style={fieldStyle()}
                  />
                  <Button
                    testID="auth-dev-login"
                    disabled={busy() || !devToken().trim()}
                    onPress={() => {
                      void loginWithDevToken();
                    }}
                    class="rounded-(--radius) bg-primary px-4 py-2.5 active:bg-primary/90"
                  >
                    <Text class="text-sm text-primary-foreground">登录</Text>
                  </Button>
                </View>
              </If>

              <If when={phase() === "login" && isNativeDesktop()}>
                <Button
                  testID="auth-change-server"
                  onPress={() => {
                    phase.set("server");
                  }}
                  class="self-center rounded-(--radius) px-2 py-1 active:bg-muted"
                >
                  <Text class="text-xs text-muted-foreground">
                    服务端：{apiBaseUrl()} · 更改
                  </Text>
                </Button>
              </If>

              <If when={message()}>
                {(value) => (
                  <Text testID="auth-message" class="text-xs text-primary">
                    {value()}
                  </Text>
                )}
              </If>
              <If when={error()}>
                {(value) => (
                  <Text testID="auth-error" class="text-xs text-destructive">
                    {value()}
                  </Text>
                )}
              </If>
            </View>
          </Scroll>
        </View>
      </If>
    </View>
  );
}
