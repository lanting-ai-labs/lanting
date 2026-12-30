import { Clipboard, Scroll, signal, Text, token, View } from "nsh";
import { AlertDialog, Button, Checkbox, Editor, Input, Select } from "nsh/base";
import type { SelectItem } from "nsh/base";
import { promptForUpdate, shellInfo } from "nsh/updater";

import {
  createWorkspaceDomain,
  deleteWorkspaceDomain,
  getAuditWebhook,
  getSpaceSettings,
  listWorkspaceDomains,
  listModels,
  rotateAuditWebhookSecret,
  testAuditWebhook,
  updateAuditWebhook,
  updateSpaceSettings,
  verifyWorkspaceDomain,
} from "../api";
import type {
  AuditWebhook,
  ModelInfo,
  WorkspaceDomain,
  WorkspaceDomainRole,
} from "../api";
import { describeError, modelKey } from "../format";
import {
  modelCapabilitySummary,
  modelSourceLabel,
} from "./ModelSelect";

const domainRoleItems: SelectItem[] = [
  { value: "member", title: "成员（可创建会话）" },
  { value: "viewer", title: "只读成员" },
];

export interface PolicyPanelProps {
  onWorkspaceDefaultsChanged?: (defaultModel: string | null) => void;
}

export function PolicyPanel(props: PolicyPanelProps = {}) {
  const models = signal<ModelInfo[]>([]);
  const selected = signal<string[]>([]);
  const defaultModel = signal("");
  const workspaceInstructions = signal("");
  const allowedIpCidrs = signal("");
  const agentStoreBrowsing = signal(true);
  const agentStorePublishing = signal(true);
  const retentionDays = signal("");
  const runQuotaPerDay = signal("");
  const memberRunQuotaPerDay = signal("");
  const legalHold = signal(false);
  const legalHoldReason = signal("");
  const message = signal<string | null>(null);
  const saved = signal(false);
  const busy = signal(false);
  const updateMessage = signal<string | null>(null);
  const domains = signal<WorkspaceDomain[]>([]);
  const domainName = signal("");
  const domainRole = signal<WorkspaceDomainRole>("member");
  const domainMessage = signal<string | null>(null);
  const domainBusy = signal(false);
  const auditWebhook = signal<AuditWebhook | null>(null);
  const auditWebhookUrl = signal("");
  const auditWebhookEnabled = signal(false);
  const auditWebhookSecret = signal<string | null>(null);
  const auditWebhookMessage = signal<string | null>(null);
  const auditWebhookBusy = signal(false);

  const load = async (): Promise<void> => {
    try {
      const [catalogue, settings, domainRows, webhook] = await Promise.all([
        listModels({ all: true }),
        getSpaceSettings(),
        listWorkspaceDomains(),
        getAuditWebhook(),
      ]);
      models.set(catalogue);
      domains.set(domainRows);
      auditWebhook.set(webhook);
      auditWebhookUrl.set(webhook.endpoint ?? "");
      auditWebhookEnabled.set(webhook.enabled);
      selected.set(settings.allowed_models);
      const configuredDefault = settings.default_model ?? "";
      const defaultModelOption = catalogue.find(
        (model) =>
          model.id === configuredDefault ||
          modelKey(model) === configuredDefault,
      );
      defaultModel.set(defaultModelOption ? modelKey(defaultModelOption) : "");
      workspaceInstructions.set(settings.workspace_instructions ?? "");
      props.onWorkspaceDefaultsChanged?.(
        defaultModelOption ? modelKey(defaultModelOption) : null,
      );
      allowedIpCidrs.set((settings.allowed_ip_cidrs ?? []).join(", "));
      agentStoreBrowsing.set(settings.agent_store_browsing_enabled ?? true);
      agentStorePublishing.set(settings.agent_store_publishing_enabled ?? true);
      retentionDays.set(
        settings.retention_days ? String(settings.retention_days) : "",
      );
      runQuotaPerDay.set(
        settings.run_quota_per_day ? String(settings.run_quota_per_day) : "",
      );
      memberRunQuotaPerDay.set(
        settings.member_run_quota_per_day
          ? String(settings.member_run_quota_per_day)
          : "",
      );
      legalHold.set(settings.legal_hold ?? false);
      legalHoldReason.set(settings.legal_hold_reason ?? "");
    } catch (error) {
      message.set(describeError(error));
    }
  };

  const saveAuditWebhook = async (): Promise<void> => {
    auditWebhookMessage.set(null);
    auditWebhookSecret.set(null);
    const url = auditWebhookUrl().trim();
    if (auditWebhookEnabled() && !url && !auditWebhook()?.endpoint) {
      auditWebhookMessage.set("启用前请填写 Webhook URL");
      return;
    }
    auditWebhookBusy.set(true);
    try {
      const saved = await updateAuditWebhook(
        auditWebhookEnabled(),
        url || undefined,
      );
      auditWebhook.set(saved);
      auditWebhookUrl.set(saved.endpoint ?? "");
      auditWebhookEnabled.set(saved.enabled);
      auditWebhookSecret.set(saved.secret ?? null);
      auditWebhookMessage.set(saved.enabled ? "审计日志外送已保存" : "审计日志外送已关闭");
    } catch (error) {
      auditWebhookMessage.set(describeError(error));
    } finally {
      auditWebhookBusy.set(false);
    }
  };

  const rotateAuditSecret = async (): Promise<void> => {
    auditWebhookMessage.set(null);
    auditWebhookBusy.set(true);
    try {
      const rotated = await rotateAuditWebhookSecret();
      auditWebhook.set(rotated);
      auditWebhookSecret.set(rotated.secret ?? null);
      auditWebhookMessage.set("签名密钥已轮换，旧密钥立即失效");
    } catch (error) {
      auditWebhookMessage.set(describeError(error));
    } finally {
      auditWebhookBusy.set(false);
    }
  };

  const sendAuditTest = async (): Promise<void> => {
    auditWebhookMessage.set(null);
    auditWebhookBusy.set(true);
    try {
      await testAuditWebhook();
      auditWebhookMessage.set("测试事件已进入投递队列");
    } catch (error) {
      auditWebhookMessage.set(describeError(error));
    } finally {
      auditWebhookBusy.set(false);
    }
  };

  const copyAuditSecret = async (): Promise<void> => {
    const secret = auditWebhookSecret();
    if (!secret) return;
    const result = await Clipboard.writeText(secret);
    auditWebhookMessage.set(
      result === "failed" ? "已生成密钥，但复制失败" : "签名密钥已复制",
    );
  };

  const addDomain = async (): Promise<void> => {
    const domain = domainName().trim();
    domainMessage.set(null);
    if (!domain) {
      domainMessage.set("请输入工作区域名");
      return;
    }
    domainBusy.set(true);
    try {
      const created = await createWorkspaceDomain(domain, domainRole());
      domains.update((items) => [created, ...items]);
      domainName.set("");
      domainMessage.set("已生成 DNS TXT 验证记录");
    } catch (error) {
      domainMessage.set(describeError(error));
    } finally {
      domainBusy.set(false);
    }
  };

  const verifyDomain = async (item: WorkspaceDomain): Promise<void> => {
    domainMessage.set(null);
    domainBusy.set(true);
    try {
      const verified = await verifyWorkspaceDomain(item.id);
      domains.update((items) =>
        items.map((current) =>
          current.id === verified.id ? verified : current,
        ),
      );
      domainMessage.set("域名已验证，匹配的已验证邮箱会自动加入空间");
    } catch (error) {
      domainMessage.set(describeError(error));
    } finally {
      domainBusy.set(false);
    }
  };

  const removeDomain = async (item: WorkspaceDomain): Promise<void> => {
    const result = await AlertDialog.show({
      closeOnBackdropPress: true,
      title: "移除工作区域名？",
      description: `${item.domain} 的新登录将不再自动加入此空间。`,
      actions: [
        { id: "cancel", label: "取消", role: "cancel" },
        { id: "delete", label: "移除", role: "destructive" },
      ],
    });
    if (result.action !== "delete") return;
    domainMessage.set(null);
    domainBusy.set(true);
    try {
      await deleteWorkspaceDomain(item.id);
      domains.update((items) => items.filter((current) => current.id !== item.id));
      domainMessage.set("域名已移除");
    } catch (error) {
      domainMessage.set(describeError(error));
    } finally {
      domainBusy.set(false);
    }
  };

  const toggle = (key: string, checked: boolean): void => {
    saved.set(false);
    if (!checked && defaultModel() === key) {
      defaultModel.set("");
    }
    selected.update((items) =>
      checked
        ? items.includes(key)
          ? items
          : [...items, key]
        : items.filter((item) => item !== key),
    );
  };

  const defaultModelItems = (): SelectItem[] => [
    { value: "", title: "部署默认模型" },
    ...models()
      .filter(
        (model) =>
          selected().length === 0 ||
          selected().includes(modelKey(model)) ||
          selected().includes(model.id),
      )
      .map((model) => ({
        value: modelKey(model),
        title: model.display_name,
      })),
  ];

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
    const rawMemberQuota = memberRunQuotaPerDay().trim();
    const memberQuota = rawMemberQuota ? Number(rawMemberQuota) : null;
    if (
      memberQuota !== null &&
      (!Number.isInteger(memberQuota) ||
        memberQuota < 1 ||
        memberQuota > 1_000_000)
    ) {
      message.set("成员每日运行配额需为 1–1000000 的整数，留空表示不限制");
      return;
    }
    busy.set(true);
    try {
      const ipCidrs = allowedIpCidrs()
        .split(/[\s,]+/)
        .map((value) => value.trim())
        .filter(Boolean);
      const settings = await updateSpaceSettings(selected(), {
        allowedIpCidrs: ipCidrs,
        agentStoreBrowsingEnabled: agentStoreBrowsing(),
        agentStorePublishingEnabled: agentStorePublishing(),
        defaultModel: defaultModel() || null,
        workspaceInstructions: workspaceInstructions().trim(),
        retentionDays: retention,
        runQuotaPerDay: quota,
        memberRunQuotaPerDay: memberQuota,
        legalHold: legalHold(),
        legalHoldReason: legalHoldReason().trim() || undefined,
      });
      selected.set(settings.allowed_models);
      const configuredDefault = settings.default_model ?? "";
      const defaultModelOption = models().find(
        (model) =>
          model.id === configuredDefault ||
          modelKey(model) === configuredDefault,
      );
      defaultModel.set(defaultModelOption ? modelKey(defaultModelOption) : "");
      workspaceInstructions.set(settings.workspace_instructions ?? "");
      props.onWorkspaceDefaultsChanged?.(
        defaultModelOption ? modelKey(defaultModelOption) : null,
      );
      allowedIpCidrs.set((settings.allowed_ip_cidrs ?? []).join(", "));
      agentStoreBrowsing.set(settings.agent_store_browsing_enabled ?? true);
      agentStorePublishing.set(settings.agent_store_publishing_enabled ?? true);
      retentionDays.set(
        settings.retention_days ? String(settings.retention_days) : "",
      );
      runQuotaPerDay.set(
        settings.run_quota_per_day ? String(settings.run_quota_per_day) : "",
      );
      memberRunQuotaPerDay.set(
        settings.member_run_quota_per_day
          ? String(settings.member_run_quota_per_day)
          : "",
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
    <Scroll style={{ flex: 1 }} contentStyle={{ padding: 20, gap: 16 }}>
      <View class="gap-2 rounded-(--radius) border border-border p-3">
        <Text class="text-sm font-medium text-foreground">工作区默认设置</Text>
        <View class="gap-1">
          <Text class="text-xs text-muted-foreground">默认模型</Text>
          <Select
            items={defaultModelItems()}
            value={defaultModel()}
            onChange={({ value }) => {
              saved.set(false);
              defaultModel.set(value ?? "");
            }}
            accessibilityLabel="工作区默认模型"
            popupClass="rounded-(--radius) border border-border bg-popover p-1 shadow-md"
            backdropClass="bg-black/30"
            itemClass="rounded-(--radius) px-2 py-1.5 text-sm text-popover-foreground focus:bg-accent selected:font-medium"
            trigger={
              <View
                testID="policy-default-model"
                class="flex-row items-center justify-between gap-2 rounded-(--radius) border border-input bg-background px-2 py-2 active:bg-accent"
              >
                <Text class="text-sm text-foreground">
                  {defaultModelItems().find(
                    (item) => item.value === defaultModel(),
                  )?.title ?? "部署默认模型"}
                </Text>
                <Text class="text-xs text-muted-foreground">▾</Text>
              </View>
            }
          />
        </View>
        <View class="gap-1">
          <Text class="text-xs text-muted-foreground">工作区指令</Text>
          <View
            class="rounded-(--radius) border border-input"
            style={{ height: 110 }}
          >
            <Editor
              testID="policy-workspace-instructions"
              value={workspaceInstructions()}
              onChange={({ value }) => {
                saved.set(false);
                workspaceInstructions.set(value);
              }}
              language="markdown"
              lineNumbers={false}
              softWrap
              placeholder="应用于此空间内全部对话的指令"
              style={{ flex: 1 }}
            />
          </View>
        </View>
      </View>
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
                  <View class="flex-row items-center gap-1.5">
                    <Text class="text-sm text-foreground">{model().display_name}</Text>
                    <Text class="rounded-full bg-secondary px-1.5 py-0.5 text-[10px] text-muted-foreground">
                      {modelSourceLabel(model())}
                    </Text>
                  </View>
                  <Text class="text-xs text-muted-foreground">
                    {key}
                    {modelCapabilitySummary(model())
                      ? ` · ${modelCapabilitySummary(model())}`
                      : ""}
                  </Text>
                </View>
              </Checkbox>
            );
          }}
        </Each>
      </View>
      <View class="gap-2 rounded-(--radius) border border-border p-3">
        <Text class="text-sm font-medium text-foreground">审计日志外送</Text>
        <Checkbox
          testID="audit-webhook-enabled"
          checked={auditWebhookEnabled()}
          onChange={({ checked }) => auditWebhookEnabled.set(checked)}
          class="flex-row items-center gap-2 py-1"
          indicatorClass="h-4 w-4 items-center justify-center rounded border border-input checked:border-primary checked:bg-primary"
          indicator={<Text class="text-xs text-primary-foreground">✓</Text>}
        >
          <Text class="text-sm text-foreground">启用 Webhook 外送</Text>
        </Checkbox>
        <Input
          testID="audit-webhook-url"
          value={auditWebhookUrl()}
          onChange={({ value }) => auditWebhookUrl.set(value)}
          placeholder="https://siem.example.com/audit"
          autoCapitalize="none"
          autoCorrect={false}
          style={{
            paddingHorizontal: 10,
            paddingVertical: 8,
            borderWidth: 1,
            borderColor: token("input"),
            borderRadius: 8,
          }}
        />
        <View class="flex-row flex-wrap items-center gap-2">
          <Button
            testID="audit-webhook-save"
            disabled={auditWebhookBusy()}
            onPress={() => {
              void saveAuditWebhook();
            }}
            class="rounded-(--radius) bg-primary px-3 py-2 active:bg-primary/90 disabled:opacity-50"
          >
            <Text class="text-sm text-primary-foreground">保存外送</Text>
          </Button>
          <Button
            testID="audit-webhook-rotate"
            disabled={auditWebhookBusy() || !auditWebhook()?.configured}
            onPress={() => {
              void rotateAuditSecret();
            }}
            class="rounded-(--radius) border border-border px-3 py-2 active:bg-muted disabled:opacity-50"
          >
            <Text class="text-sm text-foreground">轮换密钥</Text>
          </Button>
          <Button
            testID="audit-webhook-test"
            disabled={auditWebhookBusy() || !auditWebhook()?.enabled}
            onPress={() => {
              void sendAuditTest();
            }}
            class="rounded-(--radius) border border-border px-3 py-2 active:bg-muted disabled:opacity-50"
          >
            <Text class="text-sm text-foreground">发送测试</Text>
          </Button>
        </View>
        <If when={auditWebhookSecret()}>
          {(secret) => (
            <View class="gap-1 rounded-(--radius) bg-muted p-2">
              <Text class="text-xs text-muted-foreground">
                签名密钥仅显示一次
              </Text>
              <Text testID="audit-webhook-secret" class="text-xs text-foreground">
                {secret()}
              </Text>
              <Button
                testID="audit-webhook-copy-secret"
                onPress={() => {
                  void copyAuditSecret();
                }}
                class="self-start rounded-(--radius) border border-border px-2 py-1 active:bg-background"
              >
                <Text class="text-xs text-foreground">复制密钥</Text>
              </Button>
            </View>
          )}
        </If>
        <If when={auditWebhook()?.last_error}>
          {(error) => (
            <Text testID="audit-webhook-last-error" class="text-xs text-destructive">
              {error()}
            </Text>
          )}
        </If>
        <If when={auditWebhookMessage()}>
          {(text) => (
            <Text testID="audit-webhook-message" class="text-xs text-muted-foreground">
              {text()}
            </Text>
          )}
        </If>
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
            borderColor: token("input"),
            borderRadius: 8,
          }}
        />
        <Input
          testID="policy-member-run-quota"
          value={memberRunQuotaPerDay()}
          onChange={({ value }) => {
            saved.set(false);
            memberRunQuotaPerDay.set(value);
          }}
          placeholder="成员每日 run 上限（1–1000000，留空不限制）"
          autoCapitalize="none"
          autoCorrect={false}
          style={{
            paddingHorizontal: 10,
            paddingVertical: 8,
            borderWidth: 1,
            borderColor: token("input"),
            borderRadius: 8,
          }}
        />
      </View>
      <View class="gap-2 rounded-(--radius) border border-border p-3">
        <Text class="text-sm font-medium text-foreground">工作区 IP 允许列表</Text>
        <Input
          testID="policy-allowed-ip-cidrs"
          value={allowedIpCidrs()}
          onChange={({ value }) => {
            saved.set(false);
            allowedIpCidrs.set(value);
          }}
          placeholder="允许的 CIDR，逗号分隔；留空不限制"
          autoCapitalize="none"
          autoCorrect={false}
          style={{
            paddingHorizontal: 10,
            paddingVertical: 8,
            borderWidth: 1,
            borderColor: token("input"),
            borderRadius: 8,
          }}
        />
      </View>
      <View class="gap-2 rounded-(--radius) border border-border p-3">
        <Text class="text-sm font-medium text-foreground">Agent Store 策略</Text>
        <Checkbox
          testID="policy-agent-store-browsing"
          checked={agentStoreBrowsing()}
          onChange={({ checked }) => {
            saved.set(false);
            agentStoreBrowsing.set(checked);
          }}
          class="flex-row items-center gap-2 py-1"
          indicatorClass="h-4 w-4 items-center justify-center rounded border border-input checked:border-primary checked:bg-primary"
          indicator={<Text class="text-xs text-primary-foreground">✓</Text>}
        >
          <Text class="text-sm text-foreground">允许浏览和安装外部 Agent</Text>
        </Checkbox>
        <Checkbox
          testID="policy-agent-store-publishing"
          checked={agentStorePublishing()}
          onChange={({ checked }) => {
            saved.set(false);
            agentStorePublishing.set(checked);
          }}
          class="flex-row items-center gap-2 py-1"
          indicatorClass="h-4 w-4 items-center justify-center rounded border border-input checked:border-primary checked:bg-primary"
          indicator={<Text class="text-xs text-primary-foreground">✓</Text>}
        >
          <Text class="text-sm text-foreground">允许发布 Agent 到商店</Text>
        </Checkbox>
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
            borderColor: token("input"),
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
            borderColor: token("input"),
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
        <Text class="text-sm font-medium text-foreground">已验证工作区域名</Text>
        <Text class="text-xs text-muted-foreground">
          完成 DNS TXT 验证后，使用该域名且邮箱已验证的新用户会自动加入当前空间。
        </Text>
        <View class="flex-row flex-wrap items-center gap-2">
          <Input
            testID="workspace-domain-input"
            value={domainName()}
            onChange={({ value }) => domainName.set(value)}
            placeholder="example.com"
            autoCapitalize="none"
            autoCorrect={false}
            style={{
              flex: 1,
              minWidth: 180,
              paddingHorizontal: 10,
              paddingVertical: 8,
              borderWidth: 1,
              borderColor: token("input"),
              borderRadius: 8,
            }}
          />
          <Select
            items={domainRoleItems}
            value={domainRole()}
            onChange={({ value }) =>
              domainRole.set(value as WorkspaceDomainRole)
            }
            accessibilityLabel="自动加入角色"
          />
          <Button
            testID="workspace-domain-add"
            disabled={domainBusy()}
            onPress={() => {
              void addDomain();
            }}
            class="rounded-(--radius) bg-primary px-3 py-2 active:bg-primary/90 disabled:opacity-50"
          >
            <Text class="text-sm text-primary-foreground">添加域名</Text>
          </Button>
        </View>
        <If when={domainMessage()}>
          {(text) => (
            <Text
              testID="workspace-domain-message"
              class="text-xs text-muted-foreground"
            >
              {text()}
            </Text>
          )}
        </If>
        <Each of={domains()} key={(item) => item.id}>
          {(item) => (
            <View class="gap-2 rounded-(--radius) border border-border p-2">
              <View class="flex-row flex-wrap items-center gap-2">
                <View class="flex-1" style={{ minWidth: 160 }}>
                  <Text class="text-sm text-foreground">{item().domain}</Text>
                  <Text class="text-xs text-muted-foreground">
                    {item().auto_join_role === "viewer"
                      ? "自动加入为只读成员"
                      : "自动加入为成员"}
                    {" · "}
                    {item().verified ? "已验证" : "待验证"}
                  </Text>
                </View>
                <If when={!item().verified}>
                  <Button
                    testID={`workspace-domain-verify-${item().id}`}
                    disabled={domainBusy()}
                    onPress={() => {
                      void verifyDomain(item());
                    }}
                    class="rounded-(--radius) border border-border px-2 py-1 active:bg-muted disabled:opacity-50"
                  >
                    <Text class="text-xs text-foreground">验证 DNS</Text>
                  </Button>
                </If>
                <Button
                  testID={`workspace-domain-delete-${item().id}`}
                  disabled={domainBusy()}
                  onPress={() => {
                    void removeDomain(item());
                  }}
                  class="rounded-(--radius) px-2 py-1 active:bg-muted disabled:opacity-50"
                >
                  <Text class="text-xs text-destructive">移除</Text>
                </Button>
              </View>
              <If when={!item().verified}>
                <View class="gap-1 rounded-(--radius) bg-muted p-2">
                  <Text class="text-xs text-muted-foreground">
                    TXT 记录名：{item().verification_record}
                  </Text>
                  <Text class="text-xs text-foreground">
                    TXT 记录值：{item().verification_value}
                  </Text>
                </View>
              </If>
            </View>
          )}
        </Each>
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
