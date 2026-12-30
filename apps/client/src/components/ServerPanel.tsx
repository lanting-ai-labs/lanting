import { signal, Text, token, View } from "nsh";
import { Button, Input } from "nsh/base";

import {
  apiBaseUrl,
  clientConfigFilePath,
  isWebClient,
  loadClientConfig,
  saveClientConfig,
} from "../config";
import { describeError } from "../format";

export interface ServerPanelProps {
  onSaved?: () => void | Promise<void>;
}

const fieldStyle = () => ({
  paddingHorizontal: 10,
  paddingVertical: 9,
  borderWidth: 1,
  borderColor: token("input"),
  borderRadius: 10,
});

function normalizeUrl(raw: string): string {
  const value = raw.trim().replace(/\/+$/, "");
  if (!/^https?:\/\//.test(value)) {
    throw new Error("服务端地址必须以 http:// 或 https:// 开头");
  }
  const parsed = new URL(value);
  if (parsed.protocol !== "http:" && parsed.protocol !== "https:") {
    throw new Error("服务端地址必须使用 HTTP 或 HTTPS");
  }
  return parsed.toString().replace(/\/+$/, "");
}

export function ServerPanel(props: ServerPanelProps) {
  const web = isWebClient();
  const serverUrl = signal("");
  const serverName = signal("");
  const configPath = signal<string | null>(null);
  const message = signal<string | null>(null);
  const error = signal<string | null>(null);
  const busy = signal(false);

  const load = async (): Promise<void> => {
    try {
      const config = await loadClientConfig();
      serverUrl.set(config.serverUrl ?? (web ? apiBaseUrl() : ""));
      serverName.set(config.serverName ?? "");
      configPath.set(await clientConfigFilePath());
    } catch (err) {
      error.set(describeError(err));
    }
  };
  void load();

  const testConnection = async (): Promise<void> => {
    error.set(null);
    message.set(null);
    let base: string;
    try {
      base = normalizeUrl(serverUrl());
    } catch (err) {
      error.set(describeError(err));
      return;
    }
    busy.set(true);
    try {
      const health = await fetch(`${base}/healthz`, {
        headers: { Accept: "application/json" },
      });
      if (!health.ok) throw new Error(`健康检查失败（HTTP ${health.status}）`);
      const auth = await fetch(`${base}/auth/config`, {
        headers: { Accept: "application/json" },
      });
      if (!auth.ok) throw new Error(`认证配置读取失败（HTTP ${auth.status}）`);
      const config = (await auth.json()) as { mode?: string };
      const mode =
        config.mode === "password"
          ? "账号密码"
          : config.mode === "oidc"
            ? "OIDC"
            : config.mode === "saml"
              ? "SAML"
              : "开发令牌";
      message.set(`连接成功 · 认证方式：${mode}`);
    } catch (err) {
      error.set(`连接失败：${describeError(err)}`);
    } finally {
      busy.set(false);
    }
  };

  const save = async (): Promise<void> => {
    error.set(null);
    message.set(null);
    if (web) {
      message.set("Web 客户端始终使用当前站点地址");
      return;
    }
    let url: string;
    try {
      url = normalizeUrl(serverUrl());
    } catch (err) {
      error.set(describeError(err));
      return;
    }
    busy.set(true);
    try {
      const saved = await saveClientConfig({
        serverUrl: url,
        serverName: serverName().trim(),
      });
      serverUrl.set(saved.serverUrl ?? url);
      message.set("服务端配置已保存");
      await props.onSaved?.();
    } catch (err) {
      error.set(describeError(err));
    } finally {
      busy.set(false);
    }
  };

  return (
    <View class="gap-3">
      <View class="gap-1">
        <Text class="text-sm font-semibold text-foreground">服务端连接</Text>
        <Text class="text-xs text-muted-foreground">
          客户端直接连接你配置的 Lanting 服务端，无需重新编译。
        </Text>
      </View>

      <View class="gap-1">
        <Text class="text-xs font-medium text-muted-foreground">服务端地址</Text>
        <Input
          testID="server-url-input"
          value={serverUrl()}
          readonly={web}
          onChange={({ value }) => serverUrl.set(value)}
          placeholder="http://127.0.0.1:8080"
          autoCapitalize="none"
          autoCorrect={false}
          style={fieldStyle()}
        />
      </View>

      <View class="gap-1">
        <Text class="text-xs font-medium text-muted-foreground">显示名称（可选）</Text>
        <Input
          testID="server-name-input"
          value={serverName()}
          readonly={web}
          onChange={({ value }) => serverName.set(value)}
          placeholder="团队 Lanting"
          style={fieldStyle()}
        />
      </View>

      <View class="flex-row flex-wrap items-center gap-2">
        <Button
          testID="server-test"
          disabled={busy() || web}
          onPress={() => {
            void testConnection();
          }}
          class="rounded-(--radius) border border-border px-3 py-1.5 active:bg-muted"
        >
          <Text class="text-xs text-foreground">测试连接</Text>
        </Button>
        <Button
          testID="server-save"
          disabled={busy() || web}
          onPress={() => {
            void save();
          }}
          class="rounded-(--radius) bg-primary px-3 py-1.5 active:bg-primary/90"
        >
          <Text class="text-xs text-primary-foreground">保存配置</Text>
        </Button>
        <If when={configPath()}>
          {(path) => (
            <Text
              testID="server-config-path"
              class="text-[11px] text-muted-foreground"
              style={{ numberOfLines: 1 }}
            >
              配置文件：{path()}
            </Text>
          )}
        </If>
      </View>

      <If when={web}>
        <Text class="text-xs text-muted-foreground">
          当前 Web 地址：{apiBaseUrl()}
        </Text>
      </If>
      <If when={message()}>
        {(value) => (
          <Text testID="server-message" class="text-xs text-primary">
            {value()}
          </Text>
        )}
      </If>
      <If when={error()}>
        {(value) => (
          <Text testID="server-error" class="text-xs text-destructive">
            {value()}
          </Text>
        )}
      </If>
    </View>
  );
}
