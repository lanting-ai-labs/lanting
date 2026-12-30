import type { WorkspacePlugin } from "./api";

/** A custom plugin command shown in the composer's add menu. */
export interface PluginCommand {
  id: string;
  pluginId: string;
  pluginName: string;
  name: string;
  title: string;
  description: string;
  prompt: string;
}

function text(value: unknown): string {
  return typeof value === "string" ? value.trim() : "";
}

/**
 * Reads the declarative `commands` array from enabled workspace plugins.
 *
 * Manifest shape:
 * `{ "commands": [{ "name": "summarize", "title": "总结", "prompt": "..." }] }`
 */
export function workspacePluginCommands(
  plugins: readonly WorkspacePlugin[],
): PluginCommand[] {
  const out: PluginCommand[] = [];
  const seen = new Set<string>();
  for (const plugin of plugins) {
    if (!plugin.enabled) continue;
    const raw = plugin.manifest?.commands;
    if (!Array.isArray(raw)) continue;
    for (const item of raw) {
      if (!item || typeof item !== "object" || Array.isArray(item)) continue;
      const record = item as Record<string, unknown>;
      const prompt = text(record.prompt);
      if (!prompt) continue;
      const name = text(record.name) || text(record.id) || "command";
      const id = `${plugin.plugin_id}:${name}`;
      if (seen.has(id)) continue;
      seen.add(id);
      out.push({
        id,
        pluginId: plugin.plugin_id,
        pluginName: plugin.name,
        name,
        title: text(record.title) || name,
        description: text(record.description),
        prompt,
      });
    }
  }
  return out;
}
