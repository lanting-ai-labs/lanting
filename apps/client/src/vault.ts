import { platform, Storage } from "nsh";
import { Keychain } from "client-native";

const SERVICE = "ai.lanting.client";
const ACCOUNT = "access-token";

function usesNativeKeychain(): boolean {
  return platform.os === "macos" || platform.os === "windows" || platform.os === "linux";
}

/** Stores the access token in the OS credential store on desktop. */
export async function storeAccessToken(token: string): Promise<void> {
  if (usesNativeKeychain()) {
    await Keychain.set(SERVICE, ACCOUNT, token);
    return;
  }
  await Storage.setItem("auth.token", token);
}

/** Reads a token from the OS store, with a legacy Storage fallback. */
export async function loadAccessToken(): Promise<string | null> {
  const legacy = await Storage.getItem("auth.token");
  if (legacy) return legacy;
  if (!usesNativeKeychain()) return null;
  return Keychain.get(SERVICE, ACCOUNT);
}

/** Removes the token from both the native store and the legacy key. */
export async function removeAccessToken(): Promise<void> {
  if (usesNativeKeychain()) {
    try {
      await Keychain.delete(SERVICE, ACCOUNT);
    } catch {
      // Clearing a locked/missing keychain must still clear the legacy key.
    }
  }
  await Storage.removeItem("auth.token");
}
