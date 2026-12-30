import { Extensions } from "nsh/extensions";
import { checkForExtension, downloadExtension, installedExtensions } from "nsh/updater";

export const SKILL_EXTENSION_ID = "ai.lanting.skill-ui";

export interface ExtensionUpdateResult {
  id: string;
  version: string;
  build: number;
  restartRequired: boolean;
}

/** Installed signed extension packages visible to the running launcher. */
export function listInstalledExtensions() {
  return Extensions.list().map((extension) => ({
    ...extension,
    installed: installedExtensions().some((item) => item.id === extension.id),
  }));
}

/**
 * Activates launcher-installed extensions and binds the app's plugin API so
 * later runtime installs can activate without restarting.
 */
export function activateExtensions(api: unknown) {
  return Extensions.activate(api);
}

/** Installs or upgrades a signed `.nshpkg` package and activates it at once. */
export function installExtension(bytes: Uint8Array | ArrayBuffer) {
  return Extensions.install(bytes);
}

/** Deactivates an extension, runs its cleanup, and removes its package. */
export function uninstallExtension(id: string) {
  return Extensions.uninstall(id);
}

/** Checks the signed extension feed and stages a newer package if present. */
export async function updateSkillExtension(
  url?: string,
): Promise<ExtensionUpdateResult | null> {
  const available = await checkForExtension(SKILL_EXTENSION_ID, url ? { url } : undefined);
  if (!available) return null;
  await downloadExtension(available);
  return {
    id: available.id,
    version: available.version,
    build: available.build,
    restartRequired: true,
  };
}
