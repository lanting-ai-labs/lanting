import { signal, Text, token, View } from "nsh";
import { AlertDialog, Button, Input } from "nsh/base";

import {
  createServiceAccount,
  createServiceAccountToken,
  deleteServiceAccount,
  listServiceAccounts,
  listServiceAccountTokens,
  revokeServiceAccountToken,
  setServiceAccountEnabled,
} from "../api";
import type {
  ServiceAccount,
  ServiceAccountRole,
  ServiceAccountToken,
} from "../api";
import { describeError } from "../format";

const fieldStyle = {
  paddingHorizontal: 10,
  paddingVertical: 8,
  borderWidth: 1,
  borderColor: token("input"),
  borderRadius: 8,
};

const roles: ServiceAccountRole[] = ["owner", "admin", "member", "viewer"];

export function ServiceAccountsPanel() {
  const accounts = signal<ServiceAccount[]>([]);
  const tokens = signal<ServiceAccountToken[]>([]);
  const accountName = signal("");
  const accountRole = signal<ServiceAccountRole>("member");
  const selectedAccountId = signal<string | null>(null);
  const tokenName = signal("");
  const tokenScopes = signal("codex");
  const tokenTtlDays = signal("30");
  const createdToken = signal<string | null>(null);
  const message = signal<string | null>(null);
  const busy = signal(false);

  const loadAccounts = async (): Promise<void> => {
    try {
      const rows = await listServiceAccounts();
      accounts.set(rows);
      if (selectedAccountId() && !rows.some((row) => row.id === selectedAccountId())) {
        selectedAccountId.set(null);
        tokens.set([]);
      }
    } catch (error) {
      message.set(describeError(error));
    }
  };

  const loadTokens = async (accountId: string): Promise<void> => {
    try {
      tokens.set(await listServiceAccountTokens(accountId));
    } catch (error) {
      message.set(describeError(error));
    }
  };

  const addAccount = async (): Promise<void> => {
    const name = accountName().trim();
    if (!name) {
      message.set("请填写 Service Account 名称");
      return;
    }
    message.set(null);
    busy.set(true);
    try {
      const created = await createServiceAccount(name, accountRole());
      accounts.update((list) => [created, ...list]);
      accountName.set("");
      selectedAccountId.set(created.id);
      tokens.set([]);
      createdToken.set(null);
    } catch (error) {
      message.set(describeError(error));
    } finally {
      busy.set(false);
    }
  };

  const toggleAccount = async (account: ServiceAccount): Promise<void> => {
    if (account.enabled) {
      const result = await AlertDialog.show({
      closeOnBackdropPress: true,
        title: "停用 Service Account？",
        description: `“${account.name}” 停用后，它的全部访问令牌会立即撤销。`,
        actions: [
          { id: "cancel", label: "取消", role: "cancel" },
          { id: "disable", label: "停用", role: "destructive" },
        ],
      });
      if (result.action !== "disable") return;
    }
    message.set(null);
    busy.set(true);
    try {
      const updated = await setServiceAccountEnabled(account.id, !account.enabled);
      accounts.update((list) =>
        list.map((item) => (item.id === updated.id ? updated : item)),
      );
      if (selectedAccountId() === updated.id) {
        await loadTokens(updated.id);
      }
    } catch (error) {
      message.set(describeError(error));
    } finally {
      busy.set(false);
    }
  };

  const removeAccount = async (account: ServiceAccount): Promise<void> => {
    const result = await AlertDialog.show({
      closeOnBackdropPress: true,
      title: "删除 Service Account？",
      description: `“${account.name}” 及其全部令牌将被永久删除。`,
      actions: [
        { id: "cancel", label: "取消", role: "cancel" },
        { id: "delete", label: "删除", role: "destructive" },
      ],
    });
    if (result.action !== "delete") return;
    message.set(null);
    busy.set(true);
    try {
      await deleteServiceAccount(account.id);
      accounts.update((list) => list.filter((item) => item.id !== account.id));
      if (selectedAccountId() === account.id) {
        selectedAccountId.set(null);
        tokens.set([]);
        createdToken.set(null);
      }
    } catch (error) {
      message.set(describeError(error));
    } finally {
      busy.set(false);
    }
  };

  const selectAccount = async (account: ServiceAccount): Promise<void> => {
    selectedAccountId.set(account.id);
    createdToken.set(null);
    message.set(null);
    await loadTokens(account.id);
  };

  const addToken = async (): Promise<void> => {
    const accountId = selectedAccountId();
    const name = tokenName().trim();
    const days = Number(tokenTtlDays());
    if (!accountId || !name) {
      message.set("请填写令牌名称");
      return;
    }
    if (!Number.isInteger(days) || days < 1 || days > 365) {
      message.set("有效期必须是 1–365 天");
      return;
    }
    const scopes = tokenScopes()
      .split(/[\s,]+/)
      .map((item) => item.trim())
      .filter(Boolean);
    message.set(null);
    busy.set(true);
    try {
      const created = await createServiceAccountToken(
        accountId,
        name,
        scopes.length > 0 ? scopes : ["codex"],
        days * 24 * 60 * 60,
      );
      createdToken.set(created.token ?? null);
      tokens.update((list) => [{ ...created, token: undefined }, ...list]);
      tokenName.set("");
    } catch (error) {
      message.set(describeError(error));
    } finally {
      busy.set(false);
    }
  };

  const revokeToken = async (accountId: string, token: ServiceAccountToken): Promise<void> => {
    const result = await AlertDialog.show({
      closeOnBackdropPress: true,
      title: "撤销访问令牌？",
      description: `“${token.name}” 撤销后无法恢复。`,
      actions: [
        { id: "cancel", label: "取消", role: "cancel" },
        { id: "revoke", label: "撤销", role: "destructive" },
      ],
    });
    if (result.action !== "revoke") return;
    message.set(null);
    busy.set(true);
    try {
      const updated = await revokeServiceAccountToken(accountId, token.id);
      tokens.update((list) =>
        list.map((item) => (item.id === updated.id ? updated : item)),
      );
    } catch (error) {
      message.set(describeError(error));
    } finally {
      busy.set(false);
    }
  };

  const selectedAccount = () =>
    accounts().find((account) => account.id === selectedAccountId()) ?? null;

  void loadAccounts();

  return (
    <View class="gap-3">
      <View class="gap-2 rounded-(--radius) border border-border p-3">
        <Text class="text-sm font-medium text-foreground">Service Accounts</Text>
        <Input
          testID="service-account-name-input"
          value={accountName()}
          onChange={({ value }) => accountName.set(value)}
          placeholder="名称（如 release-automation）"
          autoCapitalize="none"
          autoCorrect={false}
          style={fieldStyle}
        />
        <View class="flex-row flex-wrap gap-1">
          <Each of={roles} key={(role) => role}>
            {(role) => (
              <Button
                testID={`service-account-role-${role()}`}
                onPress={() => accountRole.set(role())}
                class={
                  accountRole() === role()
                    ? "rounded-(--radius) bg-primary/10 px-2 py-1"
                    : "rounded-(--radius) px-2 py-1 active:bg-muted"
                }
              >
                <Text class="text-xs text-foreground">{role()}</Text>
              </Button>
            )}
          </Each>
        </View>
        <Button
          testID="service-account-create"
          disabled={busy()}
          onPress={() => {
            void addAccount();
          }}
          class="items-center rounded-(--radius) bg-primary px-3 py-2 active:bg-primary/90 disabled:opacity-50"
        >
          <Text class="text-sm text-primary-foreground">创建 Service Account</Text>
        </Button>
        <If when={message()}>
          {(text) => (
            <Text testID="service-account-error" class="text-xs text-destructive">
              {text()}
            </Text>
          )}
        </If>
      </View>

      <Each of={accounts()} key={(account) => account.id}>
        {(account) => (
          <View
            testID={`service-account-row-${account().id}`}
            class="flex-row items-center gap-2 rounded-(--radius) border border-border p-2"
          >
            <View class="flex-1">
              <Text class="text-sm text-foreground">{account().name}</Text>
              <Text class="text-xs text-muted-foreground">
                {account().role} · {account().enabled ? "已启用" : "已停用"}
              </Text>
            </View>
            <Button
              testID={`service-account-tokens-${account().id}`}
              onPress={() => {
                void selectAccount(account());
              }}
              class="rounded-(--radius) px-2 py-1 active:bg-muted"
            >
              <Text class="text-xs text-primary">令牌</Text>
            </Button>
            <Button
              testID={`service-account-toggle-${account().id}`}
              disabled={busy()}
              onPress={() => {
                void toggleAccount(account());
              }}
              class="rounded-(--radius) px-2 py-1 active:bg-muted disabled:opacity-50"
            >
              <Text class="text-xs text-primary">
                {account().enabled ? "停用" : "启用"}
              </Text>
            </Button>
            <Button
              testID={`service-account-delete-${account().id}`}
              disabled={busy()}
              onPress={() => {
                void removeAccount(account());
              }}
              class="rounded-(--radius) px-2 py-1 active:bg-muted disabled:opacity-50"
            >
              <Text class="text-xs text-destructive">删除</Text>
            </Button>
          </View>
        )}
      </Each>

      <If when={selectedAccount()}>
        {(account) => (
          <View class="gap-2 rounded-(--radius) border border-border p-3">
            <Text class="text-sm font-medium text-foreground">
              {account().name} · Access Tokens
            </Text>
            <Input
              testID="service-account-token-name-input"
              value={tokenName()}
              onChange={({ value }) => tokenName.set(value)}
              placeholder="令牌名称（如 production-runner）"
              autoCapitalize="none"
              autoCorrect={false}
              style={fieldStyle}
            />
            <View class="flex-row gap-2">
              <Input
                testID="service-account-token-scopes-input"
                value={tokenScopes()}
                onChange={({ value }) => tokenScopes.set(value)}
                placeholder="scopes"
                autoCapitalize="none"
                autoCorrect={false}
                style={{ ...fieldStyle, flex: 1 }}
              />
              <Input
                testID="service-account-token-ttl-input"
                value={tokenTtlDays()}
                onChange={({ value }) => tokenTtlDays.set(value)}
                placeholder="有效天数"
                style={{ ...fieldStyle, width: 100 }}
              />
            </View>
            <Button
              testID="service-account-token-create"
              disabled={busy() || !account().enabled}
              onPress={() => {
                void addToken();
              }}
              class="items-center rounded-(--radius) bg-primary px-3 py-2 active:bg-primary/90 disabled:opacity-50"
            >
              <Text class="text-sm text-primary-foreground">创建令牌</Text>
            </Button>
            <If when={createdToken()}>
              {(token) => (
                <View class="gap-1 rounded-(--radius) bg-muted p-2">
                  <Text class="text-xs text-muted-foreground">新令牌（仅显示一次）</Text>
                  <Text
                    testID="service-account-created-token"
                    class="text-xs text-foreground"
                  >
                    {token()}
                  </Text>
                </View>
              )}
            </If>
            <Each of={tokens()} key={(token) => token.id}>
              {(token) => (
                <View
                  testID={`service-account-token-row-${token().id}`}
                  class="flex-row items-center gap-2 rounded-(--radius) bg-muted/40 p-2"
                >
                  <View class="flex-1">
                    <Text class="text-xs text-foreground">{token().name}</Text>
                    <Text class="text-[11px] text-muted-foreground">
                      {token().scopes.join(", ")} · {token().expires_at.slice(0, 10)}
                      {token().revoked_at ? " · 已撤销" : ""}
                    </Text>
                  </View>
                  <If when={!token().revoked_at}>
                    <Button
                      testID={`service-account-token-revoke-${token().id}`}
                      disabled={busy()}
                      onPress={() => {
                        void revokeToken(account().id, token());
                      }}
                      class="rounded-(--radius) px-2 py-1 active:bg-muted disabled:opacity-50"
                    >
                      <Text class="text-xs text-destructive">撤销</Text>
                    </Button>
                  </If>
                </View>
              )}
            </Each>
          </View>
        )}
      </If>
    </View>
  );
}
