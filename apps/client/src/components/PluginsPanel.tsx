import { Picker, Scroll, signal, Text, token, View } from "nsh";
import { AlertDialog, Button, Input } from "nsh/base";

import {
  createPlugin,
  deletePlugin,
  listPlugins,
  updatePlugin,
} from "../api";
import type { WorkspacePlugin } from "../api";
import {
  loadClientConfig,
  saveClientConfig,
} from "../config";
import {
  installExtension,
  listInstalledExtensions,
  uninstallExtension,
  updateSkillExtension,
} from "../extensions";
import { describeError } from "../format";
import { workspacePluginCommands } from "../plugins";
import type { ExtensionInfo } from "nsh/extensions";

export interface PluginsPanelProps {
  onChanged?: () => void;
}

const fieldStyle = () => ({
  paddingHorizontal: 10,
  paddingVertical: 9,
  borderWidth: 1,
  borderColor: token("input"),
  borderRadius: 8,
});

function pluginStateLabel(state: ExtensionInfo["state"]): string {
  switch (state) {
    case "running":
      return "运行中";
    case "trial":
      return "首次试用";
    case "incompatible":
      return "版本不兼容";
    case "failed":
      return "激活失败";
  }
}

function normalizeManifestUrl(raw: string): string | undefined {
  const value = raw.trim();
  if (!value) return undefined;
  const parsed = new URL(value);
  if (parsed.protocol !== "http:" && parsed.protocol !== "https:") {
    throw new Error("地址必须使用 HTTP 或 HTTPS");
  }
  return parsed.toString();
}

export function PluginsPanel(props: PluginsPanelProps = {}) {
  const plugins = signal<WorkspacePlugin[]>([]);
  const extensions = signal<Array<ExtensionInfo & { installed: boolean }>>([]);
  const editingId = signal<string | null>(null);
  const pluginId = signal("");
  const name = signal("");
  const version = signal("");
  const description = signal("");
  const manifestUrl = signal("");
  const manifestJson = signal("{}");
  const enabled = signal(true);
  const marketplaceUrl = signal("");
  const message = signal<string | null>(null);
  const error = signal<string | null>(null);
  const busy = signal(false);

  const load = async (): Promise<void> => {
    try {
      const [pluginList, config] = await Promise.all([
        listPlugins(),
        loadClientConfig(),
      ]);
      plugins.set(pluginList);
      marketplaceUrl.set(config.pluginMarketUrl ?? "");
    } catch (err) {
      error.set(describeError(err));
    }
    refreshExtensions();
  };

  const refreshExtensions = (): void => {
    try {
      extensions.set(listInstalledExtensions());
    } catch (err) {
      extensions.set([]);
      error.set(describeError(err));
    }
  };

  const resetForm = (): void => {
    editingId.set(null);
    pluginId.set("");
    name.set("");
    version.set("");
    description.set("");
    manifestUrl.set("");
    manifestJson.set("{}");
    enabled.set(true);
  };

  const startEdit = (plugin: WorkspacePlugin): void => {
    editingId.set(plugin.id);
    pluginId.set(plugin.plugin_id);
    name.set(plugin.name);
    version.set(plugin.version);
    description.set(plugin.description);
    manifestUrl.set(plugin.manifest_url ?? "");
    manifestJson.set(JSON.stringify(plugin.manifest ?? {}, null, 2));
    enabled.set(plugin.enabled);
    error.set(null);
    message.set(null);
  };

  const parseManifest = (): Record<string, unknown> => {
    const raw = manifestJson().trim();
    if (!raw) return {};
    const parsed = JSON.parse(raw) as unknown;
    if (!parsed || Array.isArray(parsed) || typeof parsed !== "object") {
      throw new Error("插件清单必须是 JSON 对象");
    }
    return parsed as Record<string, unknown>;
  };

  const savePlugin = async (): Promise<void> => {
    const id = pluginId().trim();
    const displayName = name().trim();
    if (!id || !displayName) {
      error.set("请填写插件标识和名称");
      return;
    }
    error.set(null);
    message.set(null);
    busy.set(true);
    try {
      const manifest = parseManifest();
      const url = normalizeManifestUrl(manifestUrl());
      const input = {
        plugin_id: id,
        name: displayName,
        version: version().trim(),
        description: description().trim(),
        manifest_url: url ?? null,
        manifest,
        enabled: enabled(),
      };
      const saved = editingId()
        ? await updatePlugin(editingId()!, input)
        : await createPlugin(input);
      plugins.update((rows) =>
        editingId()
          ? rows.map((row) => (row.id === saved.id ? saved : row))
          : [saved, ...rows],
      );
      props.onChanged?.();
      message.set(editingId() ? "插件已更新" : "插件已创建并加入团队配置");
      resetForm();
    } catch (err) {
      error.set(describeError(err));
    } finally {
      busy.set(false);
    }
  };

  const togglePlugin = async (plugin: WorkspacePlugin): Promise<void> => {
    error.set(null);
    try {
      const updated = await updatePlugin(plugin.id, { enabled: !plugin.enabled });
      plugins.update((rows) =>
        rows.map((row) => (row.id === updated.id ? updated : row)),
      );
      props.onChanged?.();
    } catch (err) {
      error.set(describeError(err));
    }
  };

  const removePlugin = async (plugin: WorkspacePlugin): Promise<void> => {
    const result = await AlertDialog.show({
      closeOnBackdropPress: true,
      title: "删除插件？",
      description: plugin.name,
      actions: [
        { id: "cancel", label: "取消", role: "cancel" },
        { id: "delete", label: "删除", role: "destructive" },
      ],
    });
    if (result.action !== "delete") return;
    error.set(null);
    try {
      await deletePlugin(plugin.id);
      plugins.update((rows) => rows.filter((row) => row.id !== plugin.id));
      props.onChanged?.();
    } catch (err) {
      error.set(describeError(err));
    }
  };

  const saveMarketplace = async (): Promise<void> => {
    error.set(null);
    message.set(null);
    try {
      const url = normalizeManifestUrl(marketplaceUrl());
      await saveClientConfig({ pluginMarketUrl: url });
      marketplaceUrl.set(url ?? "");
      message.set("插件市场地址已保存");
    } catch (err) {
      error.set(describeError(err));
    }
  };

  const checkMarketplaceUpdate = async (): Promise<void> => {
    error.set(null);
    message.set(null);
    busy.set(true);
    try {
      const update = await updateSkillExtension(marketplaceUrl().trim() || undefined);
      message.set(
        update
          ? `已下载扩展 ${update.version} (${update.build})，下次启动生效`
          : "当前没有可用更新",
      );
      refreshExtensions();
    } catch (err) {
      error.set(describeError(err));
    } finally {
      busy.set(false);
    }
  };

  const installLocalExtension = async (): Promise<void> => {
    error.set(null);
    message.set(null);
    try {
      const picked = await Picker.pickFiles({
        multiple: false,
        limit: 1,
        maxSize: 64 * 1024 * 1024,
        filters: [{ name: "Lanting Extension", extensions: ["nshpkg"] }],
      });
      const item = picked[0];
      if (!item) return;
      if (!item.file || item.status === "tooLarge") {
        error.set("扩展包超过 64 MB 或无法读取");
        return;
      }
      const bytes = new Uint8Array(await item.file.arrayBuffer());
      const activation = await installExtension(bytes);
      if (!activation.ok) {
        throw new Error(
          activation.error instanceof Error
            ? activation.error.message
            : String(activation.error ?? "扩展激活失败"),
        );
      }
      message.set(`已安装并启用扩展 ${activation.id}`);
      refreshExtensions();
    } catch (err) {
      error.set(describeError(err));
    }
  };

  const removeExtension = async (
    extension: ExtensionInfo & { installed: boolean },
  ): Promise<void> => {
    const result = await AlertDialog.show({
      closeOnBackdropPress: true,
      title: "卸载扩展？",
      description: `${extension.id} · ${extension.version}`,
      actions: [
        { id: "cancel", label: "取消", role: "cancel" },
        { id: "delete", label: "卸载", role: "destructive" },
      ],
    });
    if (result.action !== "delete") return;
    error.set(null);
    message.set(null);
    try {
      await uninstallExtension(extension.id);
      message.set(`已卸载扩展 ${extension.id}`);
      refreshExtensions();
    } catch (err) {
      error.set(describeError(err));
    }
  };

  void load();

  return (
    <Scroll style={{ flex: 1 }} contentStyle={{ padding: 20, gap: 16 }}>
      <If when={message()}>
        {(value) => (
          <Text testID="plugins-message" class="text-xs text-primary">
            {value()}
          </Text>
        )}
      </If>
      <If when={error()}>
        {(value) => (
          <Text testID="plugins-error" class="text-xs text-destructive">
            {value()}
          </Text>
        )}
      </If>

      <View class="gap-2 rounded-(--radius) border border-border p-3">
        <Text class="text-sm font-semibold text-foreground">插件市场</Text>
        <Text class="text-xs text-muted-foreground">
          配置签名扩展的更新源，并管理本机已安装的 NSH 扩展包。
        </Text>
        <Input
          testID="plugin-market-url"
          value={marketplaceUrl()}
          onChange={({ value }) => marketplaceUrl.set(value)}
          placeholder="https://plugins.example.invalid/latest.json"
          autoCapitalize="none"
          autoCorrect={false}
          style={fieldStyle()}
        />
        <View class="flex-row flex-wrap items-center gap-2">
          <Button
            testID="plugin-market-save"
            onPress={() => {
              void saveMarketplace();
            }}
            class="rounded-(--radius) bg-primary px-3 py-1.5 active:bg-primary/90"
          >
            <Text class="text-xs text-primary-foreground">保存市场地址</Text>
          </Button>
          <Button
            testID="plugin-market-check"
            disabled={busy()}
            onPress={() => {
              void checkMarketplaceUpdate();
            }}
            class="rounded-(--radius) border border-border px-3 py-1.5 active:bg-muted disabled:opacity-50"
          >
            <Text class="text-xs text-foreground">检查更新</Text>
          </Button>
          <Button
            testID="plugin-extension-install"
            disabled={busy()}
            onPress={() => {
              void installLocalExtension();
            }}
            class="rounded-(--radius) border border-border px-3 py-1.5 active:bg-muted disabled:opacity-50"
          >
            <Text class="text-xs text-foreground">安装 .nshpkg</Text>
          </Button>
          <Button
            testID="plugin-extension-refresh"
            onPress={refreshExtensions}
            class="rounded-(--radius) px-3 py-1.5 active:bg-muted"
          >
            <Text class="text-xs text-muted-foreground">刷新扩展</Text>
          </Button>
        </View>
        <If
          when={extensions().length > 0}
          else={
            <Text class="text-xs text-muted-foreground">
              当前没有已安装的系统扩展包
            </Text>
          }
        >
          <View class="gap-1.5">
            <Each of={extensions()} key={(extension) => extension.id}>
              {(extension) => (
                <View
                  testID={`plugin-extension-${extension().id}`}
                  class="flex-row items-center justify-between gap-2 rounded-(--radius) bg-muted/30 px-2.5 py-2"
                >
                  <View class="min-w-0 flex-1 gap-0.5">
                    <Text class="text-xs font-medium text-foreground">
                      {extension().id}
                    </Text>
                    <Text class="text-[11px] text-muted-foreground">
                      v{extension().version} · {pluginStateLabel(extension().state)}
                    </Text>
                  </View>
                  <Button
                    testID={`plugin-extension-uninstall-${extension().id}`}
                    onPress={() => {
                      void removeExtension(extension());
                    }}
                    class="rounded-full px-2 py-1 active:bg-destructive/10"
                  >
                    <Text class="text-[11px] text-destructive">卸载</Text>
                  </Button>
                </View>
              )}
            </Each>
          </View>
        </If>
      </View>

      <View class="gap-2 rounded-(--radius) border border-border p-3">
        <Text class="text-sm font-semibold text-foreground">自定义插件</Text>
        <Text class="text-xs text-muted-foreground">
          插件清单的 commands 会出现在聊天输入框的 + 菜单中，并随空间继承。
        </Text>
        <View class="flex-row flex-wrap gap-2">
          <Input
            testID="plugin-id-input"
            value={pluginId()}
            onChange={({ value }) => pluginId.set(value)}
            placeholder="插件标识，如 team.review"
            autoCapitalize="none"
            autoCorrect={false}
            style={{ ...fieldStyle(), flex: 1, minWidth: 180 }}
          />
          <Input
            testID="plugin-name-input"
            value={name()}
            onChange={({ value }) => name.set(value)}
            placeholder="插件名称"
            style={{ ...fieldStyle(), flex: 1, minWidth: 180 }}
          />
          <Input
            testID="plugin-version-input"
            value={version()}
            onChange={({ value }) => version.set(value)}
            placeholder="版本，如 1.0.0"
            style={{ ...fieldStyle(), width: 140 }}
          />
        </View>
        <Input
          testID="plugin-description-input"
          value={description()}
          onChange={({ value }) => description.set(value)}
          placeholder="插件说明"
          style={fieldStyle()}
        />
        <Input
          testID="plugin-manifest-url-input"
          value={manifestUrl()}
          onChange={({ value }) => manifestUrl.set(value)}
          placeholder="清单地址（可选）"
          autoCapitalize="none"
          autoCorrect={false}
          style={fieldStyle()}
        />
        <Input
          testID="plugin-manifest-input"
          value={manifestJson()}
          multiline
          onChange={({ value }) => manifestJson.set(value)}
          placeholder='{"commands":[{"name":"review","title":"评审","prompt":"请评审当前内容"}]}'
          autoCapitalize="none"
          autoCorrect={false}
          style={{ ...fieldStyle(), minHeight: 112 }}
        />
        <View class="flex-row flex-wrap items-center gap-2">
          <Button
            testID="plugin-save"
            disabled={busy() || !pluginId().trim() || !name().trim()}
            onPress={() => {
              void savePlugin();
            }}
            class="rounded-(--radius) bg-primary px-3 py-1.5 active:bg-primary/90 disabled:opacity-50"
          >
            <Text class="text-xs text-primary-foreground">
              {editingId() ? "保存修改" : "创建插件"}
            </Text>
          </Button>
          <If when={Boolean(editingId())}>
            <Button
              testID="plugin-cancel-edit"
              onPress={resetForm}
              class="rounded-(--radius) border border-border px-3 py-1.5 active:bg-muted"
            >
              <Text class="text-xs text-foreground">取消编辑</Text>
            </Button>
          </If>
        </View>
      </View>

      <View class="gap-2 rounded-(--radius) border border-border p-3">
        <Text class="text-sm font-semibold text-foreground">
          当前空间插件 · {plugins().length}
        </Text>
        <If
          when={plugins().length > 0}
          else={
            <Text class="text-xs text-muted-foreground">还没有自定义插件</Text>
          }
        >
          <View class="gap-2">
            <Each of={plugins()} key={(plugin) => plugin.id}>
              {(plugin) => (
                <View
                  testID={`plugin-row-${plugin().id}`}
                  class="gap-1.5 rounded-(--radius) bg-muted/30 p-2.5"
                >
                  <View class="flex-row items-center justify-between gap-2">
                    <View class="min-w-0 flex-1">
                      <Text class="text-sm font-medium text-foreground">
                        {plugin().name}
                        {plugin().version ? ` · ${plugin().version}` : ""}
                      </Text>
                      <Text class="text-[11px] text-muted-foreground">
                        {plugin().plugin_id}
                        {plugin().enabled ? " · 已启用" : " · 已停用"}
                        {" · "}
                        {workspacePluginCommands([plugin()]).length} 个命令
                      </Text>
                    </View>
                    <View class="flex-row items-center gap-1">
                      <Button
                        testID={`plugin-toggle-${plugin().id}`}
                        onPress={() => {
                          void togglePlugin(plugin());
                        }}
                        class="rounded-full px-2 py-1 active:bg-background"
                      >
                        <Text class="text-[11px] text-foreground">
                          {plugin().enabled ? "停用" : "启用"}
                        </Text>
                      </Button>
                      <Button
                        testID={`plugin-edit-${plugin().id}`}
                        onPress={() => startEdit(plugin())}
                        class="rounded-full px-2 py-1 active:bg-background"
                      >
                        <Text class="text-[11px] text-foreground">编辑</Text>
                      </Button>
                      <Button
                        testID={`plugin-delete-${plugin().id}`}
                        onPress={() => {
                          void removePlugin(plugin());
                        }}
                        class="rounded-full px-2 py-1 active:bg-destructive/10"
                      >
                        <Text class="text-[11px] text-destructive">删除</Text>
                      </Button>
                    </View>
                  </View>
                  <If when={Boolean(plugin().description)}>
                    <Text class="text-xs text-muted-foreground">
                      {plugin().description}
                    </Text>
                  </If>
                </View>
              )}
            </Each>
          </View>
        </If>
      </View>
    </Scroll>
  );
}
