import { platform, Storage } from "nsh";
import { Keychain } from "client-native";

const SERVICE = "ai.lanting.client";
const ACCOUNT = "access-token";
const REFRESH_ACCOUNT = "refresh-token";
const ACCOUNTS_KEY = "auth.accounts";
const ACTIVE_ACCOUNT_KEY = "auth.active_account";
let cachedAccessToken: string | null | undefined;

export interface StoredAccount {
  user_id: string;
  email: string;
  display_name: string;
}

function usesNativeKeychain(): boolean {
  if (
    platform.os !== "macos" &&
    platform.os !== "windows" &&
    platform.os !== "linux"
  ) {
    return false;
  }
  // Headless NSH tests report version "0.0". Never let a test run read,
  // overwrite or delete the developer's real OS keychain entries.
  if (platform.version === "0.0") return false;
  const expectedHost =
    platform.os === "macos"
      ? "darwin"
      : platform.os === "windows"
        ? "win32"
        : "linux";
  const hostPlatform = (
    globalThis as { process?: { platform?: string } }
  ).process?.platform;
  return !hostPlatform || hostPlatform === expectedHost;
}

/** Stores the access token in the OS credential store on desktop. */
export async function storeAccessToken(token: string): Promise<void> {
  const previous = cachedAccessToken;
  cachedAccessToken = token;
  if (usesNativeKeychain()) {
    try {
      Keychain.set(SERVICE, ACCOUNT, token);
    } catch (error) {
      if (cachedAccessToken === token) cachedAccessToken = previous;
      throw error;
    }
    return;
  }
  await Storage.setItem("auth.token", token);
}

/** Reads a token from the OS store, with a legacy Storage fallback. */
export async function loadAccessToken(): Promise<string | null> {
  const legacy = await Storage.getItem("auth.token");
  if (legacy) {
    cachedAccessToken = legacy;
    return legacy;
  }
  if (!usesNativeKeychain()) return null;
  if (cachedAccessToken !== undefined) return cachedAccessToken;
  const token = Keychain.get(SERVICE, ACCOUNT);
  if (token) cachedAccessToken = token;
  return token;
}

/** Removes the token from both the native store and the legacy key. */
export async function removeAccessToken(): Promise<void> {
  cachedAccessToken = null;
  if (usesNativeKeychain()) {
    try {
      Keychain.delete(SERVICE, ACCOUNT);
    } catch {
      // Clearing a locked/missing keychain must still clear the legacy key.
    }
  }
  await Storage.removeItem("auth.token");
}

/** Stores the OIDC refresh token in the OS credential store on desktop. */
export async function storeRefreshToken(token: string): Promise<void> {
  if (usesNativeKeychain()) {
    await Keychain.set(SERVICE, REFRESH_ACCOUNT, token);
    return;
  }
  if (platform.os === "web") return;
  await Storage.setItem("auth.refresh_token", token);
}

/** Reads a stored OIDC refresh token. */
export async function loadRefreshToken(): Promise<string | null> {
  if (usesNativeKeychain()) {
    return Keychain.get(SERVICE, REFRESH_ACCOUNT);
  }
  if (platform.os === "web") return null;
  return Storage.getItem("auth.refresh_token");
}

/** Removes the stored OIDC refresh token. */
export async function removeRefreshToken(): Promise<void> {
  if (usesNativeKeychain()) {
    try {
      await Keychain.delete(SERVICE, REFRESH_ACCOUNT);
    } catch {
      // Clearing a missing or locked keychain is still safe.
    }
  }
  await Storage.removeItem("auth.refresh_token");
}

function accountStorageKey(base: string, userId: string): string {
  return `${base}.${userId}`;
}

function accountKeychainName(base: string, userId: string): string {
  return `${base}:${userId}`;
}

async function storeAccountAccessToken(userId: string, token: string): Promise<void> {
  if (usesNativeKeychain()) {
    await Keychain.set(SERVICE, accountKeychainName(ACCOUNT, userId), token);
    return;
  }
  await Storage.setItem(accountStorageKey("auth.token", userId), token);
}

async function loadAccountAccessToken(userId: string): Promise<string | null> {
  const legacy = await Storage.getItem(accountStorageKey("auth.token", userId));
  if (legacy) return legacy;
  if (!usesNativeKeychain()) return null;
  return Keychain.get(SERVICE, accountKeychainName(ACCOUNT, userId));
}

async function removeAccountAccessToken(userId: string): Promise<void> {
  if (usesNativeKeychain()) {
    try {
      await Keychain.delete(SERVICE, accountKeychainName(ACCOUNT, userId));
    } catch {
      // Clearing a locked/missing keychain must still clear storage.
    }
  }
  await Storage.removeItem(accountStorageKey("auth.token", userId));
}

async function storeAccountRefreshToken(userId: string, token: string): Promise<void> {
  if (usesNativeKeychain()) {
    await Keychain.set(SERVICE, accountKeychainName(REFRESH_ACCOUNT, userId), token);
    return;
  }
  if (platform.os === "web") return;
  await Storage.setItem(accountStorageKey("auth.refresh_token", userId), token);
}

async function loadAccountRefreshToken(userId: string): Promise<string | null> {
  if (usesNativeKeychain()) {
    return Keychain.get(SERVICE, accountKeychainName(REFRESH_ACCOUNT, userId));
  }
  if (platform.os === "web") return null;
  return Storage.getItem(accountStorageKey("auth.refresh_token", userId));
}

async function removeAccountRefreshToken(userId: string): Promise<void> {
  if (usesNativeKeychain()) {
    try {
      await Keychain.delete(SERVICE, accountKeychainName(REFRESH_ACCOUNT, userId));
    } catch {
      // Clearing a locked/missing keychain must still clear storage.
    }
  }
  await Storage.removeItem(accountStorageKey("auth.refresh_token", userId));
}

/** Lists saved accounts that can be switched without another login. */
export async function loadAccounts(): Promise<StoredAccount[]> {
  try {
    const raw = await Storage.getItem(ACCOUNTS_KEY);
    if (!raw) return [];
    const parsed = JSON.parse(raw) as unknown;
    if (!Array.isArray(parsed)) return [];
    return parsed.filter(
      (item): item is StoredAccount =>
        Boolean(item) &&
        typeof item === "object" &&
        typeof (item as StoredAccount).user_id === "string" &&
        typeof (item as StoredAccount).email === "string" &&
        typeof (item as StoredAccount).display_name === "string",
    );
  } catch {
    return [];
  }
}

async function saveAccounts(accounts: StoredAccount[]): Promise<void> {
  await Storage.setItem(ACCOUNTS_KEY, JSON.stringify(accounts));
}

/** Returns the active saved account id, if any. */
export async function getActiveAccountId(): Promise<string | null> {
  return Storage.getItem(ACTIVE_ACCOUNT_KEY);
}

/** Copies the current active tokens into the account's saved slot. */
export async function rememberActiveAccount(account: StoredAccount): Promise<void> {
  const token = await loadAccessToken();
  if (!token) return;
  try {
    await storeAccountAccessToken(account.user_id, token);
    const refresh = await loadRefreshToken().catch(() => null);
    if (refresh) await storeAccountRefreshToken(account.user_id, refresh);
  } catch {
    // A locked/unavailable keychain must not break workspace discovery.
    return;
  }
  const accounts = await loadAccounts();
  const next = [
    account,
    ...accounts.filter((item) => item.user_id !== account.user_id),
  ];
  await saveAccounts(next);
  await Storage.setItem(ACTIVE_ACCOUNT_KEY, account.user_id);
}

/** Keeps the active account's saved tokens in sync after a refresh. */
export async function syncActiveAccountTokens(): Promise<void> {
  const userId = await getActiveAccountId();
  if (!userId) return;
  try {
    const token = await loadAccessToken();
    if (token) await storeAccountAccessToken(userId, token);
    const refresh = await loadRefreshToken().catch(() => null);
    if (refresh) await storeAccountRefreshToken(userId, refresh);
  } catch {
    // Refreshing the active token must succeed even if backup storage fails.
  }
}

/** Switches the active vault tokens to one saved account. */
export async function switchStoredAccount(userId: string): Promise<void> {
  const token = await loadAccountAccessToken(userId);
  if (!token) throw new Error("该账号需要重新登录");
  await Storage.removeItem("auth.token");
  await Storage.removeItem("auth.refresh_token");
  await storeAccessToken(token);
  const refresh = await loadAccountRefreshToken(userId);
  if (refresh) await storeRefreshToken(refresh);
  else await removeRefreshToken();
  await Storage.setItem(ACTIVE_ACCOUNT_KEY, userId);
}

/** Removes one saved account and its tokens, returning the remaining accounts. */
export async function removeStoredAccount(userId: string): Promise<StoredAccount[]> {
  await Promise.all([
    removeAccountAccessToken(userId),
    removeAccountRefreshToken(userId),
  ]);
  const accounts = (await loadAccounts()).filter((item) => item.user_id !== userId);
  await saveAccounts(accounts);
  if ((await getActiveAccountId()) === userId) {
    await Storage.removeItem(ACTIVE_ACCOUNT_KEY);
  }
  return accounts;
}
