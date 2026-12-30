import { Scroll, signal, Text, View } from "nsh";
import { Button } from "nsh/base";

import { getUsageBreakdown } from "../api";
import type { UsageBreakdown } from "../api";
import { describeError } from "../format";

function formatTokens(value: number): string {
  return value.toLocaleString("en-US");
}

export function UsagePanel() {
  const days = signal(30);
  const breakdown = signal<UsageBreakdown | null>(null);
  const message = signal<string | null>(null);
  const busy = signal(false);

  const load = async (rangeDays = days()): Promise<void> => {
    days.set(rangeDays);
    message.set(null);
    busy.set(true);
    try {
      const to = new Date();
      const from = new Date(to.getTime() - rangeDays * 24 * 60 * 60 * 1000);
      breakdown.set(
        await getUsageBreakdown({
          from: from.toISOString(),
          to: to.toISOString(),
        }),
      );
    } catch (error) {
      message.set(describeError(error));
    } finally {
      busy.set(false);
    }
  };

  void load();

  return (
    <Scroll testID="usage-panel" style={{ flex: 1 }} contentStyle={{ padding: 20, gap: 16 }}>
      <View class="flex-row items-center justify-between gap-2">
        <Text class="text-sm font-semibold text-foreground">用量分析</Text>
        <View class="flex-row items-center gap-2">
          <Button
            testID="usage-range-7"
            onPress={() => {
              void load(7);
            }}
            class={
              days() === 7
                ? "rounded-(--radius) bg-primary/10 px-2 py-1"
                : "rounded-(--radius) border border-border px-2 py-1 active:bg-muted"
            }
          >
            <Text class="text-xs text-foreground">近 7 天</Text>
          </Button>
          <Button
            testID="usage-range-30"
            onPress={() => {
              void load(30);
            }}
            class={
              days() === 30
                ? "rounded-(--radius) bg-primary/10 px-2 py-1"
                : "rounded-(--radius) border border-border px-2 py-1 active:bg-muted"
            }
          >
            <Text class="text-xs text-foreground">近 30 天</Text>
          </Button>
          <Button
            testID="usage-refresh"
            disabled={busy()}
            onPress={() => {
              void load();
            }}
            class="rounded-(--radius) border border-border px-2 py-1 active:bg-muted disabled:opacity-50"
          >
            <Text class="text-xs text-foreground">刷新</Text>
          </Button>
        </View>
      </View>

      <If when={message()}>
        {(text) => (
          <Text testID="usage-error" class="text-xs text-destructive">
            {text()}
          </Text>
        )}
      </If>

      <If when={breakdown()}>
        {(data) => (
          <View class="gap-3">
            <View class="flex-row flex-wrap gap-2">
              <View class="min-w-36 flex-1 gap-0.5 rounded-(--radius) border border-border p-3">
                <Text class="text-xs text-muted-foreground">输入 tokens</Text>
                <Text testID="usage-total-input" class="text-lg font-semibold text-foreground">
                  {formatTokens(data().total.input_tokens)}
                </Text>
              </View>
              <View class="min-w-36 flex-1 gap-0.5 rounded-(--radius) border border-border p-3">
                <Text class="text-xs text-muted-foreground">输出 tokens</Text>
                <Text testID="usage-total-output" class="text-lg font-semibold text-foreground">
                  {formatTokens(data().total.output_tokens)}
                </Text>
              </View>
              <View class="min-w-36 flex-1 gap-0.5 rounded-(--radius) border border-border p-3">
                <Text class="text-xs text-muted-foreground">运行次数</Text>
                <Text testID="usage-total-runs" class="text-lg font-semibold text-foreground">
                  {data().total.runs}
                </Text>
              </View>
            </View>

            <View class="gap-2 rounded-(--radius) border border-border p-3">
              <Text class="text-sm font-medium text-foreground">按模型</Text>
              <If when={data().by_model.length === 0}>
                <Text class="text-xs text-muted-foreground">暂无数据</Text>
              </If>
              <Each
                of={data().by_model}
                key={(slice) => `${slice.provider}:${slice.model}`}
              >
                {(slice) => (
                  <View
                    testID={`usage-model-${slice().provider}:${slice().model}`}
                    class="flex-row items-center justify-between gap-2 rounded-(--radius) bg-muted/40 px-2 py-1.5"
                  >
                    <Text class="flex-1 text-xs text-foreground">
                      {slice().provider}:{slice().model}
                    </Text>
                    <Text class="text-xs text-muted-foreground">
                      {formatTokens(slice().input_tokens)} in / {formatTokens(slice().output_tokens)} out · {slice().runs} runs
                    </Text>
                  </View>
                )}
              </Each>
            </View>

            <View class="gap-2 rounded-(--radius) border border-border p-3">
              <Text class="text-sm font-medium text-foreground">按成员</Text>
              <If when={data().by_member.length === 0}>
                <Text class="text-xs text-muted-foreground">暂无数据</Text>
              </If>
              <Each of={data().by_member} key={(slice, index) => `${slice.user_id ?? "unknown"}-${index}`}>
                {(slice) => (
                  <View
                    testID={`usage-member-${slice().display_name}`}
                    class="flex-row items-center justify-between gap-2 rounded-(--radius) bg-muted/40 px-2 py-1.5"
                  >
                    <View class="flex-1">
                      <Text class="text-xs text-foreground">{slice().display_name}</Text>
                      <Text class="text-[11px] text-muted-foreground">{slice().email}</Text>
                    </View>
                    <Text class="text-xs text-muted-foreground">
                      {formatTokens(slice().input_tokens + slice().output_tokens)} tokens · {slice().runs} runs
                    </Text>
                  </View>
                )}
              </Each>
            </View>

            <View class="gap-2 rounded-(--radius) border border-border p-3">
              <Text class="text-sm font-medium text-foreground">按日期（UTC）</Text>
              <If when={data().by_day.length === 0}>
                <Text class="text-xs text-muted-foreground">暂无数据</Text>
              </If>
              <Each of={data().by_day} key={(slice) => slice.date}>
                {(slice) => (
                  <View
                    testID={`usage-day-${slice().date}`}
                    class="flex-row items-center justify-between gap-2 rounded-(--radius) bg-muted/40 px-2 py-1.5"
                  >
                    <Text class="text-xs text-foreground">{slice().date}</Text>
                    <Text class="text-xs text-muted-foreground">
                      {formatTokens(slice().input_tokens + slice().output_tokens)} tokens · {slice().runs} runs
                    </Text>
                  </View>
                )}
              </Each>
            </View>
          </View>
        )}
      </If>
    </Scroll>
  );
}
