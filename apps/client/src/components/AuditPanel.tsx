import { Clipboard, List, signal, Text, token, View } from "nsh";
import { Button, Input } from "nsh/base";

import { exportAuditEvents, exportComplianceData, listAuditEvents } from "../api";
import type { AuditEvent } from "../api";
import { describeError } from "../format";

export function AuditPanel() {
  const events = signal<AuditEvent[]>([]);
  const message = signal<string | null>(null);
  const format = signal<"json" | "csv">("json");
  const action = signal("");
  const exporting = signal(false);
  const exportMessage = signal<string | null>(null);
  const complianceFormat = signal<"jsonl" | "csv">("jsonl");
  const complianceQuery = signal("");
  const complianceExporting = signal(false);
  const complianceMessage = signal<string | null>(null);

  const load = async (): Promise<void> => {
    try {
      events.set(await listAuditEvents(200));
    } catch (error) {
      message.set(describeError(error));
    }
  };

  void load();

  const exportEvents = async (): Promise<void> => {
    exportMessage.set(null);
    exporting.set(true);
    try {
      const text = await exportAuditEvents({
        format: format(),
        action: action().trim() || undefined,
      });
      const result = await Clipboard.writeText(text);
      exportMessage.set(result === "failed" ? "导出完成，但复制失败" : "审计事件已导出并复制");
    } catch (error) {
      exportMessage.set(describeError(error));
    } finally {
      exporting.set(false);
    }
  };

  const exportCompliance = async (): Promise<void> => {
    complianceMessage.set(null);
    complianceExporting.set(true);
    try {
      const text = await exportComplianceData({
        format: complianceFormat(),
        q: complianceQuery().trim() || undefined,
      });
      const result = await Clipboard.writeText(text);
      complianceMessage.set(
        result === "failed" ? "导出完成，但复制失败" : "合规数据已导出并复制",
      );
    } catch (error) {
      complianceMessage.set(describeError(error));
    } finally {
      complianceExporting.set(false);
    }
  };

  return (
    <View style={{ flex: 1 }}>
      <View class="flex-row flex-wrap items-center gap-2 border-b border-border px-3 py-2">
        <Text class="text-sm font-medium text-foreground">合规导出</Text>
        <Button
          testID="compliance-format-jsonl"
          onPress={() => complianceFormat.set("jsonl")}
          class={
            complianceFormat() === "jsonl"
              ? "rounded-(--radius) bg-primary/10 px-2 py-1"
              : "rounded-(--radius) border border-border px-2 py-1 active:bg-muted"
          }
        >
          <Text class="text-xs text-foreground">JSONL</Text>
        </Button>
        <Button
          testID="compliance-format-csv"
          onPress={() => complianceFormat.set("csv")}
          class={
            complianceFormat() === "csv"
              ? "rounded-(--radius) bg-primary/10 px-2 py-1"
              : "rounded-(--radius) border border-border px-2 py-1 active:bg-muted"
          }
        >
          <Text class="text-xs text-foreground">CSV</Text>
        </Button>
        <Input
          testID="compliance-query-input"
          value={complianceQuery()}
          onChange={({ value }) => complianceQuery.set(value)}
          placeholder="关键词（可选）"
          style={{ width: 180, paddingHorizontal: 8, paddingVertical: 5, borderWidth: 1, borderColor: token("input"), borderRadius: 8 }}
        />
        <Button
          testID="compliance-export"
          disabled={complianceExporting()}
          onPress={() => {
            void exportCompliance();
          }}
          class="rounded-(--radius) border border-border px-2 py-1 active:bg-muted disabled:opacity-50"
        >
          <Text class="text-xs text-foreground">
            {complianceExporting() ? "导出中…" : "导出并复制"}
          </Text>
        </Button>
        <If when={complianceMessage()}>
          {(value) => (
            <Text testID="compliance-export-message" class="text-xs text-muted-foreground">
              {value()}
            </Text>
          )}
        </If>
      </View>
      <View class="flex-row flex-wrap items-center gap-2 border-b border-border px-3 py-2">
        <Button
          testID="audit-format-json"
          onPress={() => format.set("json")}
          class={
            format() === "json"
              ? "rounded-(--radius) bg-primary/10 px-2 py-1"
              : "rounded-(--radius) border border-border px-2 py-1 active:bg-muted"
          }
        >
          <Text class="text-xs text-foreground">JSON</Text>
        </Button>
        <Button
          testID="audit-format-csv"
          onPress={() => format.set("csv")}
          class={
            format() === "csv"
              ? "rounded-(--radius) bg-primary/10 px-2 py-1"
              : "rounded-(--radius) border border-border px-2 py-1 active:bg-muted"
          }
        >
          <Text class="text-xs text-foreground">CSV</Text>
        </Button>
        <Input
          testID="audit-action-filter"
          value={action()}
          onChange={({ value }) => action.set(value)}
          placeholder="按 action 过滤（可选）"
          autoCapitalize="none"
          autoCorrect={false}
          style={{ width: 180, paddingHorizontal: 8, paddingVertical: 5, borderWidth: 1, borderColor: token("input"), borderRadius: 8 }}
        />
        <Button
          testID="audit-export"
          disabled={exporting()}
          onPress={() => {
            void exportEvents();
          }}
          class="rounded-(--radius) border border-border px-2 py-1 active:bg-muted disabled:opacity-50"
        >
          <Text class="text-xs text-foreground">
            {exporting() ? "导出中…" : "导出并复制"}
          </Text>
        </Button>
        <If when={exportMessage()}>
          {(value) => (
            <Text testID="audit-export-message" class="text-xs text-muted-foreground">
              {value()}
            </Text>
          )}
        </If>
      </View>
      <If when={message()}>
        {(value) => (
          <Text testID="audit-message" class="p-3 text-sm text-destructive">
            {value()}
          </Text>
        )}
      </If>
      <List
        testID="audit-list"
        each={events()}
        keyExtractor={(event) => String(event.id)}
        estimatedItemSize={72}
        style={{ flex: 1 }}
        empty={
          <View class="p-3">
            <Text class="text-sm text-muted-foreground">暂无审计事件</Text>
          </View>
        }
      >
        {(event) => (
          <View class="gap-1 border-b border-border px-3 py-2">
            <View class="flex-row items-center justify-between gap-2">
              <Text class="text-sm font-medium text-foreground">{event().action}</Text>
              <Text class="text-xs text-muted-foreground">
                {event().created_at ?? `#${event().id}`}
              </Text>
            </View>
            <Text class="text-xs text-muted-foreground">
              user={event().user_id ?? "system"}
              {event().resource ? ` · ${event().resource}` : ""}
            </Text>
          </View>
        )}
      </List>
    </View>
  );
}
