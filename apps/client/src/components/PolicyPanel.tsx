import { Scroll, signal, Text, View } from "nsh";
import { Button, Checkbox } from "nsh/base";
import { promptForUpdate, shellInfo } from "nsh/updater";

import {
  getSpaceSettings,
  listModels,
  updateSpaceSettings,
} from "../api";
import type { ModelInfo } from "../api";
import { describeError, modelKey } from "../format";

export function PolicyPanel() {
  const models = signal<ModelInfo[]>([]);
  const selected = signal<string[]>([]);
  const message = signal<string | null>(null);
  const saved = signal(false);
  const busy = signal(false);
  const updateMessage = signal<string | null>(null);

  const load = async (): Promise<void> => {
    try {
      const [catalogue, settings] = await Promise.all([listModels(), getSpaceSettings()]);
      models.set(catalogue);
      selected.set(settings.allowed_models);
    } catch (error) {
      message.set(describeError(error));
    }
  };

  const toggle = (key: string, checked: boolean): void => {
    saved.set(false);
    selected.update((items) =>
      checked
        ? items.includes(key)
          ? items
          : [...items, key]
        : items.filter((item) => item !== key),
    );
  };

  const save = async (): Promise<void> => {
    message.set(null);
    saved.set(false);
    busy.set(true);
    try {
      const settings = await updateSpaceSettings(selected());
      selected.set(settings.allowed_models);
      saved.set(true);
    } catch (error) {
      message.set(describeError(error));
    } finally {
      busy.set(false);
    }
  };

  const checkAppUpdate = async (): Promise<void> => {
    updateMessage.set(null);
    await promptForUpdate({ quiet: false });
    const shell = shellInfo();
    updateMessage.set(
      shell.version ? `当前应用 ${shell.version} (${shell.build ?? "?"})` : `NSH ${shell.nshVersion}`,
    );
  };

  void load();

  return (
    <Scroll style={{ flex: 1 }} contentStyle={{ padding: 12, gap: 12 }}>
      <View class="gap-2 rounded-(--radius) border border-border p-3">
        <Text class="text-sm font-medium text-foreground">Space 模型白名单</Text>
        <If when={message()}>
          {(text) => (
            <Text testID="policy-error" class="text-xs text-destructive">
              {text()}
            </Text>
          )}
        </If>
        <Each of={models()} key={(model) => modelKey(model)}>
          {(model) => {
            const key = modelKey(model());
            return (
              <Checkbox
                testID={`policy-model-${key}`}
                checked={selected().includes(key) || selected().includes(model().id)}
                onChange={({ checked }) => toggle(key, checked)}
                class="flex-row items-center gap-2 py-1"
                indicatorClass="h-4 w-4 items-center justify-center rounded border border-input checked:border-primary checked:bg-primary"
                indicator={
                  <Text class="text-xs text-primary-foreground">✓</Text>
                }
              >
                <View class="flex-1">
                  <Text class="text-sm text-foreground">{model().display_name}</Text>
                  <Text class="text-xs text-muted-foreground">{key}</Text>
                </View>
              </Checkbox>
            );
          }}
        </Each>
        <Button
          testID="policy-save"
          onPress={() => {
            void save();
          }}
          disabled={busy()}
          class="items-center rounded-(--radius) bg-primary px-3 py-2 active:bg-primary/90 disabled:opacity-50"
        >
          <Text class="text-sm text-primary-foreground">保存白名单</Text>
        </Button>
        <If when={saved()}>
          <Text testID="policy-saved" class="text-xs text-primary">
            已保存
          </Text>
        </If>
      </View>
      <View class="gap-2 rounded-(--radius) border border-border p-3">
        <Text class="text-sm font-medium text-foreground">应用更新</Text>
        <Button
          testID="policy-check-update"
          onPress={() => {
            void checkAppUpdate();
          }}
          class="items-center rounded-(--radius) bg-primary px-3 py-2 active:bg-primary/90"
        >
          <Text class="text-sm text-primary-foreground">检查更新</Text>
        </Button>
        <If when={updateMessage()}>
          {(text) => (
            <Text testID="policy-update-message" class="text-xs text-muted-foreground">
              {text()}
            </Text>
          )}
        </If>
      </View>
    </Scroll>
  );
}
