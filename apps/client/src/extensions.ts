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
 * Activates launcher-installed extensions. NSH 0.10 intentionally exposes no
 * runtime `install()`: a downloaded signed package is staged by the updater
 * and loaded by the launcher on the next start.
 */
export function activateExtensions(api: unknown) {
  return Extensions.activate(api);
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
