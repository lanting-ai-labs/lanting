import { Scroll, signal, Text, View } from "nsh";
import { Button, Checkbox, Input } from "nsh/base";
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
  const retentionDays = signal("");
  const runQuotaPerDay = signal("");
  const legalHold = signal(false);
  const legalHoldReason = signal("");
  const message = signal<string | null>(null);
  const saved = signal(false);
  const busy = signal(false);
  const updateMessage = signal<string | null>(null);

  const load = async (): Promise<void> => {
    try {
      const [catalogue, settings] = await Promise.all([listModels(), getSpaceSettings()]);
      models.set(catalogue);
      selected.set(settings.allowed_models);
      retentionDays.set(
        settings.retention_days ? String(settings.retention_days) : "",
      );
      runQuotaPerDay.set(
        settings.run_quota_per_day ? String(settings.run_quota_per_day) : "",
      );
      legalHold.set(settings.legal_hold ?? false);
      legalHoldReason.set(settings.legal_hold_reason ?? "");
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
    const rawRetention = retentionDays().trim();
    const retention = rawRetention ? Number(rawRetention) : null;
    if (
      retention !== null &&
      (!Number.isInteger(retention) || retention < 1 || retention > 3650)
    ) {
      message.set("保留天数需为 1–3650 的整数，留空表示永久保留");
      return;
    }
    const rawQuota = runQuotaPerDay().trim();
    const quota = rawQuota ? Number(rawQuota) : null;
    if (
      quota !== null &&
      (!Number.isInteger(quota) || quota < 1 || quota > 1_000_000)
    ) {
      message.set("每日运行配额需为 1–1000000 的整数，留空沿用部署默认");
      return;
    }
    busy.set(true);
    try {
      const settings = await updateSpaceSettings(selected(), {
        retentionDays: retention,
        runQuotaPerDay: quota,
        legalHold: legalHold(),
        legalHoldReason: legalHoldReason().trim() || undefined,
      });
      selected.set(settings.allowed_models);
      retentionDays.set(
        settings.retention_days ? String(settings.retention_days) : "",
      );
      runQuotaPerDay.set(
        settings.run_quota_per_day ? String(settings.run_quota_per_day) : "",
      );
      legalHold.set(settings.legal_hold ?? false);
      legalHoldReason.set(settings.legal_hold_reason ?? "");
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
      </View>
      <View class="gap-2 rounded-(--radius) border border-border p-3">
        <Text class="text-sm font-medium text-foreground">每日运行配额</Text>
        <Input
          testID="policy-run-quota"
          value={runQuotaPerDay()}
          onChange={({ value }) => {
            saved.set(false);
            runQuotaPerDay.set(value);
          }}
          placeholder="每日 run 上限（1–1000000，留空继承部署默认）"
          autoCapitalize="none"
          autoCorrect={false}
          style={{
            paddingHorizontal: 10,
            paddingVertical: 8,
            borderWidth: 1,
            borderColor: "#d0d7de",
            borderRadius: 8,
          }}
        />
      </View>
      <View class="gap-2 rounded-(--radius) border border-border p-3">
        <Text class="text-sm font-medium text-foreground">会话保留策略</Text>
        <Text class="text-xs text-muted-foreground">
          设置后 worker 会定期清理超过保留期的非临时会话；留空表示永久保留。
        </Text>
        <Input
          testID="policy-retention-days"
          value={retentionDays()}
          onChange={({ value }) => retentionDays.set(value)}
          placeholder="保留天数（1–3650，留空永久保留）"
          autoCapitalize="none"
          autoCorrect={false}
          style={{
            paddingHorizontal: 10,
            paddingVertical: 8,
            borderWidth: 1,
            borderColor: "#d0d7de",
            borderRadius: 8,
          }}
        />
      </View>
      <View class="gap-2 rounded-(--radius) border border-border p-3">
        <Text class="text-sm font-medium text-foreground">Legal Hold</Text>
        <Checkbox
          testID="policy-legal-hold"
          checked={legalHold()}
          onChange={({ checked }) => {
            saved.set(false);
            legalHold.set(checked);
          }}
          class="flex-row items-center gap-2 py-1"
          indicatorClass="h-4 w-4 items-center justify-center rounded border border-input checked:border-primary checked:bg-primary"
          indicator={<Text class="text-xs text-primary-foreground">✓</Text>}
        >
          <Text class="text-sm text-foreground">启用合规保全</Text>
        </Checkbox>
        <Input
          testID="policy-legal-hold-reason"
          value={legalHoldReason()}
          onChange={({ value }) => {
            saved.set(false);
            legalHoldReason.set(value);
          }}
          placeholder="保全原因（如诉讼编号或调查事项）"
          style={{
            paddingHorizontal: 10,
            paddingVertical: 8,
            borderWidth: 1,
            borderColor: "#d0d7de",
            borderRadius: 8,
          }}
        />
      </View>
      <Button
        testID="policy-save"
        onPress={() => {
          void save();
        }}
        disabled={busy()}
        class="items-center rounded-(--radius) bg-primary px-3 py-2 active:bg-primary/90 disabled:opacity-50"
      >
        <Text class="text-sm text-primary-foreground">保存策略</Text>
      </Button>
      <If when={saved()}>
        <Text testID="policy-saved" class="text-xs text-primary">
          已保存
        </Text>
      </If>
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
