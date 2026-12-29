import { Scroll, signal, Text, View } from "nsh";
import { Button, Editor } from "nsh/base";

import {
  importWorkspace,
  previewWorkspaceImport,
} from "../api";
import type {
  ImportCounts,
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

  return (
    <Scroll style={{ flex: 1 }} contentStyle={{ padding: 12, gap: 12 }}>
      <View class="gap-2 rounded-(--radius) border border-border p-3">
        <Text class="text-sm font-medium text-foreground">Import</Text>
        <View class="flex-row flex-wrap gap-1">
          <Each of={sources} key={(item) => item.id}>
            {(item) => (
              <Button
                testID={`import-source-${item().id}`}
                onPress={() => {
                  source.set(item().id);
                  preview.set(null);
                  result.set(null);
                }}
                class={
                  source() === item().id
                    ? "rounded-(--radius) bg-primary/10 px-2 py-1"
                    : "rounded-(--radius) px-2 py-1 active:bg-muted"
                }
              >
                <Text class="text-xs text-foreground">{item().label}</Text>
              </Button>
            )}
          </Each>
        </View>
        <View
          class="rounded-(--radius) border border-input"
          style={{ height: 230 }}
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
