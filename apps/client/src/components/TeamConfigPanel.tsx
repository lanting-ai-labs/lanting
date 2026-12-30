import { Scroll, signal, Text, View } from "nsh";
import { Button } from "nsh/base";

import { getTeamConfig } from "../api";
import type { TeamConfig } from "../api";
import { describeError, modelKey } from "../format";
import { modelCapabilitySummary, modelSourceLabel } from "./ModelSelect";

export interface TeamConfigPanelProps {
  onRefresh?: () => void;
  embedded?: boolean;
}

export function TeamConfigPanel(props: TeamConfigPanelProps = {}) {
  const config = signal<TeamConfig | null>(null);
  const message = signal<string | null>(null);
  const loading = signal(false);

  const load = async (): Promise<void> => {
    loading.set(true);
    message.set(null);
    try {
      config.set(await getTeamConfig());
    } catch (error) {
      message.set(describeError(error));
    } finally {
      loading.set(false);
    }
  };
  void load();

  const body = (
    <View class="gap-3">
      <View class="flex-row items-center justify-between gap-2">
        <View class="gap-0.5">
          <Text class="text-sm font-semibold text-foreground">团队配置</Text>
          <Text class="text-xs text-muted-foreground">
            由服务端下发并自动应用到当前空间
          </Text>
        </View>
        <Button
          testID="team-config-refresh"
          disabled={loading()}
          onPress={() => {
            void load();
            props.onRefresh?.();
          }}
          class="rounded-(--radius) border border-border px-3 py-1.5 active:bg-muted"
        >
          <Text class="text-xs text-foreground">刷新</Text>
        </Button>
      </View>

      <If when={message()}>
        {(value) => (
          <Text testID="team-config-error" class="text-xs text-destructive">
            {value()}
          </Text>
        )}
      </If>

      <If when={config()}>
        {(current) => (
          <View class="gap-3">
            <View class="gap-1 rounded-(--radius) border border-border p-3">
              <Text class="text-sm font-semibold text-foreground">
                {current().space.name}
              </Text>
              <If when={current().space.description}>
                <Text class="text-xs text-muted-foreground">
                  {current().space.description}
                </Text>
              </If>
              <Text testID="team-config-space-meta" class="text-xs text-muted-foreground">
                {current().parent_space_id
                  ? `子空间 · 默认继承父空间配置${current().inherit_from_parent ? "" : "（当前已关闭继承）"}`
                  : "根空间"}
                {" · "}
                {current().ancestors.length} 级路径
              </Text>
              <Text class="text-xs text-muted-foreground">
                默认模型：{current().default_model || "跟随服务端默认"}
              </Text>
              <If when={current().workspace_instructions}>
                <View class="gap-1 rounded-(--radius) bg-muted/40 p-2">
                  <Text class="text-[11px] font-medium text-muted-foreground">
                    工作区指令
                  </Text>
                  <Text class="text-xs text-foreground">
                    {current().workspace_instructions}
                  </Text>
                </View>
              </If>
            </View>

            <View class="gap-2 rounded-(--radius) border border-border p-3">
              <Text class="text-sm font-semibold text-foreground">
                模型 · {current().models.length}
              </Text>
              <If
                when={current().models.length > 0}
                else={
                  <Text class="text-xs text-muted-foreground">暂无可用模型</Text>
                }
              >
                <View class="flex-row flex-wrap gap-1.5">
                  <Each of={current().models} key={(model) => modelKey(model)}>
                    {(model) => (
                      <View class="flex-row items-center gap-1 rounded-full border border-border px-2.5 py-1">
                        <Text class="text-xs text-foreground">{model().display_name}</Text>
                        <Text class="text-[10px] text-muted-foreground">
                          {modelSourceLabel(model())}
                          {modelCapabilitySummary(model())
                            ? ` · ${modelCapabilitySummary(model())}`
                            : ""}
                        </Text>
                      </View>
                    )}
                  </Each>
                </View>
              </If>
            </View>

            <View class="gap-2 rounded-(--radius) border border-border p-3">
              <Text class="text-sm font-semibold text-foreground">
                MCP · {current().mcp_servers.length}
              </Text>
              <If
                when={current().mcp_servers.length > 0}
                else={<Text class="text-xs text-muted-foreground">暂无 MCP 配置</Text>}
              >
                <Each of={current().mcp_servers} key={(server) => server.id}>
                  {(server) => (
                    <View class="flex-row items-center justify-between gap-2 rounded-(--radius) bg-muted/30 px-2.5 py-2">
                      <View class="flex-1 gap-0.5">
                        <Text class="text-sm text-foreground">{server().name}</Text>
                        <Text class="text-[11px] text-muted-foreground">
                          {server().transport}
                          {server().endpoint ? ` · ${server().endpoint}` : ""}
                          {server().oauth_enabled ? " · OAuth" : ""}
                        </Text>
                      </View>
                      <Text class="text-[11px] text-muted-foreground">
                        {server().enabled ? "已启用" : "已停用"}
                      </Text>
                    </View>
                  )}
                </Each>
              </If>
            </View>

            <View class="gap-2 rounded-(--radius) border border-border p-3">
              <Text class="text-sm font-semibold text-foreground">
                Skill · {current().skills.length}
              </Text>
              <If
                when={current().skills.length > 0}
                else={<Text class="text-xs text-muted-foreground">暂无 Skill 配置</Text>}
              >
                <Each of={current().skills} key={(skill) => skill.id}>
                  {(skill) => (
                    <View class="gap-0.5 rounded-(--radius) bg-muted/30 px-2.5 py-2">
                      <Text class="text-sm text-foreground">
                        {skill().name}
                        {skill().version ? ` · ${skill().version}` : ""}
                      </Text>
                      <Text class="text-[11px] text-muted-foreground">
                        {skill().description || "无描述"}
                        {skill().enabled ? "" : " · 已停用"}
                      </Text>
                    </View>
                  )}
                </Each>
              </If>
            </View>

            <View class="gap-2 rounded-(--radius) border border-border p-3">
              <Text class="text-sm font-semibold text-foreground">
                插件 · {current().plugins.length}
              </Text>
              <If
                when={current().plugins.length > 0}
                else={<Text class="text-xs text-muted-foreground">暂无插件配置</Text>}
              >
                <Each of={current().plugins} key={(plugin) => plugin.id}>
                  {(plugin) => (
                    <View class="gap-0.5 rounded-(--radius) bg-muted/30 px-2.5 py-2">
                      <Text class="text-sm text-foreground">
                        {plugin().name}
                        {plugin().version ? ` · ${plugin().version}` : ""}
                      </Text>
                      <Text class="text-[11px] text-muted-foreground">
                        {plugin().plugin_id}
                        {plugin().enabled ? "" : " · 已停用"}
                        {plugin().manifest_url ? ` · ${plugin().manifest_url}` : ""}
                      </Text>
                    </View>
                  )}
                </Each>
              </If>
            </View>
          </View>
        )}
      </If>
    </View>
  );
  if (props.embedded) return body;
  return (
    <Scroll style={{ flex: 1 }} contentStyle={{ padding: 12 }}>
      {body}
    </Scroll>
  );
}
