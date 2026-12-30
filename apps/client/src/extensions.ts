import { Extensions } from "nsh/extensions";
import { installedExtensions } from "nsh/updater";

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
