import { Scroll, signal, Text, token, View } from "nsh";
import { Button, Checkbox, Editor, Input } from "nsh/base";

import {
  importScannedSessions,
  importWorkspace,
  previewWorkspaceImport,
  scanImportSessions,
} from "../api";
import type {
  ImportCounts,
  ImportScanSession,
  ImportSource,
  WorkspaceImportPreview,
  WorkspaceImportResult,
} from "../api";
import { describeError } from "../format";

const sources: Array<{ id: ImportSource; label: string }> = [
  { id: "claude-code", label: "Claude Code" },
  { id: "claude-cowork", label: "Claude Cowork" },
  { id: "cursor", label: "Cursor" },
  { id: "lanting", label: "Lanting" },
  { id: "generic", label: "Generic" },
];

function countSummary(counts: ImportCounts): string {
  const labels: Array<[keyof ImportCounts, string]> = [
    ["custom_instructions", "指令"],
    ["projects", "项目"],
    ["chats", "会话"],
    ["messages", "消息"],
    ["memories", "记忆"],
    ["prompts", "提示词"],
    ["skills", "Skills"],
    ["mcp_servers", "MCP"],
    ["hooks", "Hooks"],
    ["agents", "Agents"],
  ];
  return labels
    .filter(([key]) => counts[key] > 0)
    .map(([key, label]) => `${label} ${counts[key]}`)
    .join(" · ");
}

export interface ImportPanelProps {
  onImported?: () => void;
}

export function ImportPanel(props: ImportPanelProps = {}) {
  const source = signal<ImportSource>("claude-code");
  const payload = signal("{}");
  const preview = signal<WorkspaceImportPreview | null>(null);
  const result = signal<WorkspaceImportResult | null>(null);
  const message = signal<string | null>(null);
  const busy = signal(false);

  const scanPath = signal("");
  const scanSessions = signal<ImportScanSession[]>([]);
  const selectedKeys = signal<string[]>([]);
  const scanBusy = signal(false);
  const scanMessage = signal<string | null>(null);
  const scanResult = signal<WorkspaceImportResult | null>(null);

  const parsePayload = (): Record<string, unknown> | null => {
    try {
      const parsed = JSON.parse(payload()) as unknown;
      if (!parsed || typeof parsed !== "object" || Array.isArray(parsed)) {
        message.set("导入内容必须是 JSON 对象");
        return null;
      }
      return parsed as Record<string, unknown>;
    } catch (error) {
      message.set(error instanceof Error ? error.message : "JSON 解析失败");
      return null;
    }
  };

  const runPreview = async (): Promise<void> => {
    const data = parsePayload();
    if (!data) return;
    message.set(null);
    result.set(null);
    busy.set(true);
    try {
      preview.set(await previewWorkspaceImport(source(), data));
    } catch (error) {
      message.set(describeError(error));
    } finally {
      busy.set(false);
    }
  };

  const runImport = async (): Promise<void> => {
    const data = parsePayload();
    if (!data) return;
    message.set(null);
    busy.set(true);
    try {
      const imported = await importWorkspace(source(), data);
      result.set(imported);
      preview.set(null);
      props.onImported?.();
    } catch (error) {
      message.set(describeError(error));
    } finally {
      busy.set(false);
    }
  };

  const resetScan = (): void => {
    scanSessions.set([]);
    selectedKeys.set([]);
    scanMessage.set(null);
    scanResult.set(null);
  };

  const runScan = async (): Promise<void> => {
    scanMessage.set(null);
    scanResult.set(null);
    scanBusy.set(true);
    try {
      const rows = await scanImportSessions(
        source(),
        scanPath().trim() || undefined,
      );
      scanSessions.set(rows);
      selectedKeys.set(rows.map((row) => row.key));
      if (rows.length === 0) {
        scanMessage.set("未在指定目录发现可导入的会话");
      }
    } catch (error) {
      scanMessage.set(describeError(error));
    } finally {
      scanBusy.set(false);
    }
  };

  const toggleScanKey = (key: string): void => {
    selectedKeys.update((keys) =>
      keys.includes(key) ? keys.filter((item) => item !== key) : [...keys, key],
    );
  };

  const allScanSelected = (): boolean =>
    scanSessions().length > 0 &&
    scanSessions().every((session) => selectedKeys().includes(session.key));

  const toggleAllScan = (): void => {
    selectedKeys.set(
      allScanSelected() ? [] : scanSessions().map((session) => session.key),
    );
  };

  const runScanImport = async (): Promise<void> => {
    const keys = selectedKeys();
    if (keys.length === 0) {
      scanMessage.set("请至少勾选一个会话");
      return;
    }
    scanMessage.set(null);
    scanBusy.set(true);
    try {
      const imported = await importScannedSessions(source(), keys);
      scanResult.set(imported);
      scanSessions.set([]);
      selectedKeys.set([]);
      props.onImported?.();
    } catch (error) {
      scanMessage.set(describeError(error));
    } finally {
      scanBusy.set(false);
    }
  };

  return (
    <Scroll style={{ flex: 1 }} contentStyle={{ padding: 20, gap: 16 }}>
      <View class="gap-3 rounded-(--radius) border border-border bg-card p-4">
        <View class="gap-0.5">
          <Text class="text-sm font-semibold text-foreground">1. 选择导入来源</Text>
          <Text class="text-xs text-muted-foreground">
            选择需要扫描会话或读取导入包的 Agent
          </Text>
        </View>
        <View class="flex-row flex-wrap gap-1">
          <Each of={sources} key={(item) => item.id}>
            {(item) => (
              <Button
                testID={`import-source-${item().id}`}
                onPress={() => {
                  source.set(item().id);
                  resetScan();
                  preview.set(null);
                  result.set(null);
                }}
                class={
                  source() === item().id
                    ? "rounded-(--radius) bg-primary/10 px-2.5 py-1.5"
                    : "rounded-(--radius) px-2.5 py-1.5 active:bg-muted"
                }
              >
                <Text class="text-xs text-foreground">{item().label}</Text>
              </Button>
            )}
          </Each>
        </View>
      </View>

      <View class="gap-3 rounded-(--radius) border border-border bg-card p-4">
        <View class="gap-0.5">
          <Text class="text-sm font-semibold text-foreground">2. 扫描并确认会话</Text>
          <Text class="text-xs text-muted-foreground">
            扫描本机目录，人工勾选需要导入到当前空间的会话
          </Text>
        </View>
        <Input
          testID="import-scan-path"
          value={scanPath()}
          onChange={({ value }) => scanPath.set(value)}
          placeholder="扫描目录（可选，留空使用该 Agent 默认目录）"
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
        <Button
          testID="import-scan"
          disabled={scanBusy()}
          onPress={() => {
            void runScan();
          }}
          class="items-center rounded-(--radius) bg-primary px-3 py-2 active:bg-primary/90 disabled:opacity-50"
        >
          <Text class="text-sm text-primary-foreground">
            {scanBusy() ? "扫描中…" : "一键扫描"}
          </Text>
        </Button>
        <If when={scanMessage()}>
          {(text) => (
            <Text testID="import-scan-message" class="text-xs text-destructive">
              {text()}
            </Text>
          )}
        </If>

        <If when={scanSessions().length > 0}>
          <View class="gap-2 rounded-(--radius) border border-border p-2">
            <View class="flex-row items-center justify-between gap-2">
              <Text class="text-xs font-medium text-foreground">
                发现 {scanSessions().length} 个会话
              </Text>
              <Checkbox
                testID="import-scan-select-all"
                checked={allScanSelected()}
                onChange={toggleAllScan}
                class="flex-row items-center gap-1"
                indicatorClass="h-4 w-4 items-center justify-center rounded border border-input checked:border-primary checked:bg-primary"
                indicator={
                  <Text class="text-xs text-primary-foreground">✓</Text>
                }
              >
                <Text class="text-xs text-foreground">全选</Text>
              </Checkbox>
            </View>
            <Each
              of={scanSessions().map((session, index) => ({ session, index }))}
              key={(row) => row.session.key}
            >
              {(row) => (
                <View class="flex-row items-start gap-2 rounded-(--radius) bg-muted/30 p-2">
                  <Checkbox
                    testID={`import-scan-session-${row().index}`}
                    checked={selectedKeys().includes(row().session.key)}
                    onChange={() => toggleScanKey(row().session.key)}
                    class="pt-0.5"
                    indicatorClass="h-4 w-4 items-center justify-center rounded border border-input checked:border-primary checked:bg-primary"
                    indicator={
                      <Text class="text-xs text-primary-foreground">✓</Text>
                    }
                  />
                  <View class="min-w-0 flex-1 gap-0.5">
                    <Text class="text-xs font-medium text-foreground">
                      {row().session.title}
                    </Text>
                    <Text class="text-[11px] text-muted-foreground">
                      {row().session.message_count} 条消息 · {row().session.path}
                    </Text>
                    <If when={row().session.preview}>
                      <Text
                        class="text-[11px] text-muted-foreground"
                        style={{ numberOfLines: 2 }}
                      >
                        {row().session.preview}
                      </Text>
                    </If>
                  </View>
                </View>
              )}
            </Each>
            <Button
              testID="import-scan-import"
              disabled={scanBusy() || selectedKeys().length === 0}
              onPress={() => {
                void runScanImport();
              }}
              class="items-center rounded-(--radius) bg-primary px-3 py-2 active:bg-primary/90 disabled:opacity-50"
            >
              <Text class="text-sm text-primary-foreground">
                {scanBusy()
                  ? "导入中…"
                  : `导入所选（${selectedKeys().length}）`}
              </Text>
            </Button>
          </View>
        </If>

        <If when={scanResult()}>
          {(item) => (
            <View
              testID="import-scan-result"
              class="gap-1 rounded-(--radius) border border-primary/30 bg-primary/5 p-3"
            >
              <Text class="text-sm font-medium text-foreground">
                已导入 · {countSummary(item().imported) || "0 项"}
              </Text>
              <If when={countSummary(item().skipped) !== ""}>
                <Text class="text-xs text-muted-foreground">
                  已跳过 · {countSummary(item().skipped)}
                </Text>
              </If>
            </View>
          )}
        </If>
      </View>

      <View class="gap-3 rounded-(--radius) border border-border bg-card p-4">
        <View class="gap-0.5">
          <Text class="text-sm font-semibold text-foreground">3. 手动导入完整数据包</Text>
          <Text class="text-xs text-muted-foreground">
            粘贴完整导入包，先预览再导入
          </Text>
        </View>
        <View
          class="rounded-(--radius) border border-input"
          style={{ height: 200 }}
        >
          <Editor
            testID="import-payload-editor"
            value={payload()}
            onChange={({ value }) => {
              payload.set(value);
              preview.set(null);
              result.set(null);
            }}
            language="json"
            lineNumbers={false}
            softWrap
            placeholder="{}"
            style={{ flex: 1 }}
          />
        </View>
        <View class="flex-row gap-2">
          <Button
            testID="import-preview"
            disabled={busy()}
            onPress={() => {
              void runPreview();
            }}
            class="flex-1 items-center rounded-(--radius) border border-border px-3 py-2 active:bg-muted disabled:opacity-50"
          >
            <Text class="text-sm text-foreground">预览</Text>
          </Button>
          <Button
            testID="import-run"
            disabled={busy()}
            onPress={() => {
              void runImport();
            }}
            class="flex-1 items-center rounded-(--radius) bg-primary px-3 py-2 active:bg-primary/90 disabled:opacity-50"
          >
            <Text class="text-sm text-primary-foreground">导入</Text>
          </Button>
        </View>
        <If when={message()}>
          {(text) => (
            <Text testID="import-message" class="text-xs text-destructive">
              {text()}
            </Text>
          )}
        </If>
      </View>

      <If when={preview()}>
        {(item) => (
          <View
            testID="import-preview-summary"
            class="gap-2 rounded-(--radius) border border-border p-3"
          >
            <Text class="text-sm font-medium text-foreground">
              {item().source} · {countSummary(item().counts) || "无可导入项"}
            </Text>
            <Each of={item().conflicts} key={(value) => value}>
              {(value) => (
                <Text class="text-xs text-muted-foreground">冲突 · {value()}</Text>
              )}
            </Each>
            <Each of={item().warnings} key={(value) => value}>
              {(value) => (
                <Text class="text-xs text-muted-foreground">{value()}</Text>
              )}
            </Each>
            <Each of={item().needs_setup} key={(value) => value}>
              {(value) => (
                <Text class="text-xs text-muted-foreground">待配置 · {value()}</Text>
              )}
            </Each>
          </View>
        )}
      </If>

      <If when={result()}>
        {(item) => (
          <View
            testID="import-result-summary"
            class="gap-2 rounded-(--radius) border border-border p-3"
          >
            <Text class="text-sm font-medium text-foreground">
              已导入 · {countSummary(item().imported) || "0 项"}
            </Text>
            <If when={countSummary(item().skipped) !== ""}>
              <Text testID="import-result-skipped" class="text-xs text-muted-foreground">
                已跳过 · {countSummary(item().skipped)}
              </Text>
            </If>
            <Each of={item().warnings} key={(value) => value}>
              {(value) => (
                <Text class="text-xs text-muted-foreground">{value()}</Text>
              )}
            </Each>
            <Each of={item().needs_setup} key={(value) => value}>
              {(value) => (
                <Text class="text-xs text-muted-foreground">待配置 · {value()}</Text>
              )}
            </Each>
          </View>
        )}
      </If>
    </Scroll>
  );
}
