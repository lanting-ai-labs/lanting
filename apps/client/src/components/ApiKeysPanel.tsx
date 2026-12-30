import { Scroll, signal, Text, token, View } from "nsh";
import { AlertDialog, Button, Input } from "nsh/base";

import { createApiKey, deleteApiKey, listApiKeys } from "../api";
import type { Pat } from "../api";
import { describeError } from "../format";
import { ServiceAccountsPanel } from "./ServiceAccountsPanel";

const fieldStyle = {
  paddingHorizontal: 10,
  paddingVertical: 8,
  borderWidth: 1,
  borderColor: token("input"),
  borderRadius: 8,
};

export function ApiKeysPanel() {
  const keys = signal<Pat[]>([]);
  const name = signal("");
  const scopes = signal("");
  const createdToken = signal<string | null>(null);
  const message = signal<string | null>(null);
  const busy = signal(false);

  const load = async (): Promise<void> => {
    try {
      keys.set(await listApiKeys());
    } catch (error) {
      message.set(describeError(error));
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

  return (
    <Scroll style={{ flex: 1 }} contentStyle={{ padding: 20, gap: 16 }}>
      <View class="gap-2 rounded-(--radius) border border-border p-3">
        <Text class="text-sm font-medium text-foreground">创建 API 密钥</Text>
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

      <ServiceAccountsPanel />
    </Scroll>
  );
}
