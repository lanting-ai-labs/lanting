import { List, signal, Text, View } from "nsh";

import { listAuditEvents } from "../api";
import type { AuditEvent } from "../api";
import { describeError } from "../format";

export function AuditPanel() {
  const events = signal<AuditEvent[]>([]);
  const message = signal<string | null>(null);

  const load = async (): Promise<void> => {
    try {
      events.set(await listAuditEvents(200));
    } catch (error) {
      message.set(describeError(error));
    }
  };

  void load();

  return (
    <View style={{ flex: 1 }}>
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
