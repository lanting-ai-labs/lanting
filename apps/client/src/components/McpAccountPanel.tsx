import { Scroll, Text, View } from "nsh";
import type { Accessor } from "nsh";
import { Button, Dialog } from "nsh/base";

import type { McpServer } from "../api";

export interface McpAccountPanelProps {
  servers: Accessor<McpServer[]>;
  selected: Accessor<Record<string, string>>;
  onSelect: (serverId: string, connectionId: string | null) => void;
  onClose: () => void;
}

export function McpAccountPanel(props: McpAccountPanelProps) {
  const oauthServers = (): McpServer[] =>
    props.servers().filter((server) => server.oauth_enabled);

  return (
    <Dialog closeOnBackdropPress={true}
      testID="mcp-account-panel"
      open={true}
      onOpenChange={({ open }) => {
        if (!open) props.onClose();
      }}
      animation="fade"
      backdropClass="bg-black/30"
      accessibilityLabel="连接器账号"
      class="m-auto w-[560px] gap-3 rounded-(--radius) bg-background p-4"
      style={{ maxWidth: "95%" }}
    >
      <View class="flex-row items-center justify-between gap-3">
        <Text class="text-base font-semibold text-foreground">连接器账号</Text>
        <Button
          testID="mcp-account-panel-close"
          onPress={props.onClose}
          class="rounded-(--radius) border border-border px-2 py-1 active:bg-muted"
        >
          <Text class="text-xs text-foreground">关闭</Text>
        </Button>
      </View>

      <If when={oauthServers().length === 0}>
        <Text testID="mcp-account-panel-empty" class="text-sm text-muted-foreground">
          当前空间没有启用 OAuth 的 MCP Server
        </Text>
      </If>

      <Scroll style={{ maxHeight: 420 }} contentStyle={{ gap: 10 }}>
        <Each of={oauthServers()} key={(server) => server.id}>
          {(server) => (
            <View
              testID={`mcp-account-server-${server().id}`}
              class="gap-2 rounded-(--radius) border border-border p-3"
            >
              <View class="flex-row items-center justify-between gap-2">
                <Text class="text-sm font-medium text-foreground">
                  {server().name}
                </Text>
                <Button
                  testID={`mcp-account-default-${server().id}`}
                  onPress={() => props.onSelect(server().id, null)}
                  class={
                    props.selected()[server().id]
                      ? "rounded-(--radius) px-2 py-1 active:bg-muted"
                      : "rounded-(--radius) bg-primary/10 px-2 py-1 active:bg-primary/20"
                  }
                >
                  <Text class="text-xs text-primary">跟随默认</Text>
                </Button>
              </View>
              <If when={(server().oauth_connections?.length ?? 0) === 0}>
                <Text class="text-xs text-muted-foreground">
                  当前账号尚未连接此服务
                </Text>
              </If>
              <View class="flex-row flex-wrap gap-2">
                <Each
                  of={server().oauth_connections ?? []}
                  key={(connection) => connection.id}
                >
                  {(connection) => {
                    const chosen = (): boolean =>
                      props.selected()[server().id] === connection().id ||
                      (!props.selected()[server().id] &&
                        connection().is_default);
                    return (
                      <Button
                        testID={`mcp-account-choice-${server().id}-${connection().id}`}
                        onPress={() =>
                          props.onSelect(server().id, connection().id)
                        }
                        class={
                          chosen()
                            ? "rounded-(--radius) bg-primary/10 px-3 py-1.5 active:bg-primary/20"
                            : "rounded-(--radius) border border-border px-3 py-1.5 active:bg-muted"
                        }
                      >
                        <Text class="text-xs text-foreground">
                          {connection().label}
                          {connection().is_default ? " · 默认" : ""}
                        </Text>
                        <If when={Boolean(connection().account_hint)}>
                          <Text
                            class="text-[10px] text-muted-foreground"
                            style={{ numberOfLines: 1 }}
                          >
                            {connection().account_hint}
                          </Text>
                        </If>
                      </Button>
                    );
                  }}
                </Each>
              </View>
            </View>
          )}
        </Each>
      </Scroll>
    </Dialog>
  );
}
