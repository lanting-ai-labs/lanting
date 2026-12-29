import { Image, keymap, Scroll, signal, Text, View } from "nsh";
import type { Accessor } from "nsh";
import { Button } from "nsh/base";

import type {
  Agent,
  Collection,
  McpServer,
  UserFile,
} from "../api";
import {
  composerContextKindLabel,
  filterComposerContextOptions,
  groupComposerContextOptions,
} from "../composer-context";
import type {
  ComposerContextMention,
  ComposerContextOption,
} from "../composer-context";
import type { ChatAttachment } from "../format";

export const MAX_COMPOSER_ATTACHMENTS = 8;

export interface ComposerContextController {
  agents: Accessor<Agent[]>;
  selectedAgentId: Accessor<string | null>;
  onSelectAgent: (id: string | null) => void;
  files: Accessor<UserFile[]>;
  filesLoading: Accessor<boolean>;
  filesError: Accessor<string | null>;
  ensureFiles: () => void;
  collections: Accessor<Collection[]>;
  collectionsLoading: Accessor<boolean>;
  collectionsError: Accessor<string | null>;
  ensureCollections: () => void;
  selectedKnowledgeCollectionIds: Accessor<string[]>;
  onToggleKnowledgeCollection: (id: string) => void;
  mcpServers: Accessor<McpServer[]>;
  selectedMcpAccounts: Accessor<Record<string, string>>;
  onSelectMcpAccount: (serverId: string, connectionId: string | null) => void;
  attachedFileIds: Accessor<string[]>;
  onAttachFile: (file: UserFile) => void;
}

export interface ComposerContextPickerProps {
  controller: ComposerContextController;
  mention: Accessor<ComposerContextMention | null>;
  attachmentCount: Accessor<number>;
  onSelect: (option: ComposerContextOption) => void;
  onDismiss: () => void;
  onManageMcp?: () => void;
}

export interface ComposerContextChipsProps {
  controller: ComposerContextController;
  attachments: Accessor<ChatAttachment[]>;
  onRemoveAttachment: (index: number) => void;
}

function fileKindLabel(kind: UserFile["kind"]): string {
  switch (kind) {
    case "image":
      return "图片";
    case "document":
      return "文档";
    case "audio":
      return "音频";
    case "video":
      return "视频";
    default:
      return "文本";
  }
}

function buildComposerContextOptions(
  controller: ComposerContextController,
  attachmentCount: number,
): ComposerContextOption[] {
  const selectedAgentId = controller.selectedAgentId();
  const selectedAgent = controller
    .agents()
    .find((agent) => agent.id === selectedAgentId);
  const agentKnowledgeIds = selectedAgent?.knowledge_collection_ids ?? [];
  const selectedKnowledge = controller.selectedKnowledgeCollectionIds();
  const selectedMcp = controller.selectedMcpAccounts();
  const attachedFileIds = controller.attachedFileIds();
  const filesFull = attachmentCount >= MAX_COMPOSER_ATTACHMENTS;

  const agentOptions: ComposerContextOption[] = controller
    .agents()
    .filter((agent) => agent.enabled)
    .map((agent) => ({
      id: agent.id,
      kind: "agent",
      name: agent.name,
      subtitle: agent.description || agent.model,
      keywords: [agent.model, ...agent.tools],
      selected: selectedAgentId === agent.id,
    }));

  const fileOptions: ComposerContextOption[] = controller.files().map((file) => {
    const selected = attachedFileIds.includes(file.id);
    return {
      id: file.id,
      kind: "file",
      name: file.name,
      subtitle: `${fileKindLabel(file.kind)} · ${file.mime}`,
      keywords: [file.kind, file.mime],
      selected,
      disabled: filesFull && !selected,
      disabledReason: filesFull ? `最多附加 ${MAX_COMPOSER_ATTACHMENTS} 个文件` : undefined,
    };
  });

  const knowledgeOptions: ComposerContextOption[] = controller
    .collections()
    .filter(
      (collection) =>
        agentKnowledgeIds.length === 0 ||
        agentKnowledgeIds.includes(collection.id),
    )
    .map((collection) => ({
      id: collection.id,
      kind: "knowledge",
      name: collection.name,
      subtitle: collection.project_id ? "项目知识库" : "空间知识库",
      keywords: [collection.project_id ? "项目" : "空间"],
      selected: selectedKnowledge.includes(collection.id),
    }));

  const mcpOptions: ComposerContextOption[] = [];
  for (const server of controller.mcpServers()) {
    if (!server.enabled || !server.oauth_enabled) continue;
    const connections = server.oauth_connections ?? [];
    if (connections.length === 0) {
      mcpOptions.push({
        id: `${server.id}__unconnected`,
        kind: "mcp",
        name: server.name,
        subtitle: "未连接账号",
        keywords: [server.name, "oauth"],
        disabled: true,
        disabledReason: "当前账号尚未连接此服务",
        serverId: server.id,
      });
      continue;
    }
    for (const connection of connections) {
      mcpOptions.push({
        id: `${server.id}-${connection.id}`,
        kind: "mcp",
        name: connection.label || server.name,
        subtitle: [
          server.name,
          connection.account_hint,
          connection.is_default ? "默认" : "",
        ]
          .filter(Boolean)
          .join(" · "),
        keywords: [server.name, connection.label, connection.account_hint],
        selected: selectedMcp[server.id] === connection.id,
        serverId: server.id,
        connectionId: connection.id,
      });
    }
  }

  return [
    ...agentOptions,
    ...fileOptions,
    ...knowledgeOptions,
    ...mcpOptions,
  ];
}

function ComposerContextShortcuts(props: {
  enabledCount: number;
  onMove: (delta: number) => void;
  onChoose: () => void;
  onDismiss: () => void;
}) {
  keymap.bind(
    "up",
    () => props.onMove(-1),
    { when: "always", overFocused: true, repeat: true },
  );
  keymap.bind(
    "down",
    () => props.onMove(1),
    { when: "always", overFocused: true, repeat: true },
  );
  if (props.enabledCount > 0) {
    keymap.bind("enter", () => props.onChoose(), {
      when: "always",
      overFocused: true,
    });
    keymap.bind("tab", () => props.onChoose(), {
      when: "always",
      overFocused: true,
    });
  }
  keymap.bind("escape", () => props.onDismiss(), {
    when: "always",
    overFocused: true,
  });
  return <View style={{ width: 0, height: 0 }} />;
}

export function ComposerContextPicker(props: ComposerContextPickerProps) {
  const activeIndex = signal(0);
  const activeQuery = signal<string | null>(null);
  const rawOptions = (): ComposerContextOption[] =>
    buildComposerContextOptions(
      props.controller,
      props.attachmentCount(),
    );
  const filteredOptions = (): ComposerContextOption[] =>
    filterComposerContextOptions(
      rawOptions(),
      props.mention()?.query ?? "",
    );
  const grouped = () => groupComposerContextOptions(filteredOptions());
  const enabledOptions = (): ComposerContextOption[] =>
    filteredOptions().filter((option) => !option.disabled);
  const activePosition = (): number => {
    const count = enabledOptions().length;
    if (count === 0) return -1;
    const query = props.mention()?.query ?? "";
    const index = activeQuery() === query ? activeIndex() : 0;
    return Math.min(Math.max(index, 0), count - 1);
  };
  const activeOption = (): ComposerContextOption | null => {
    const position = activePosition();
    return position >= 0 ? enabledOptions()[position] ?? null : null;
  };
  const moveActive = (delta: number): void => {
    const count = enabledOptions().length;
    if (count === 0) return;
    const current = activePosition();
    activeQuery.set(props.mention()?.query ?? "");
    activeIndex.set((current + delta + count) % count);
  };
  const chooseActive = (): void => {
    const option = activeOption();
    if (option) props.onSelect(option);
  };
  const loading = (): boolean =>
    props.controller.filesLoading() ||
    props.controller.collectionsLoading();
  const errors = (): string[] =>
    [
      props.controller.filesError(),
      props.controller.collectionsError(),
    ].filter((value): value is string => Boolean(value));

  return (
    <If when={Boolean(props.mention())}>
      <View
        testID="composer-context-menu"
        class="gap-1.5 border-t border-border bg-popover px-3 py-2"
        accessibilityLabel="上下文选择"
        role="region"
      >
        <View class="flex-row items-center justify-between gap-2">
          <Text class="text-xs font-medium text-foreground">
            {props.mention()?.query
              ? `上下文 · @${props.mention()?.query}`
              : "选择上下文"}
          </Text>
          <Button
            testID="composer-context-close"
            onPress={props.onDismiss}
            class="rounded-(--radius) px-2 py-0.5 active:bg-muted"
          >
            <Text class="text-[11px] text-muted-foreground">关闭</Text>
          </Button>
        </View>

        <If when={loading()}>
          <Text
            testID="composer-context-loading"
            class="text-xs text-muted-foreground"
            accessibilityLiveRegion="polite"
          >
            正在加载上下文…
          </Text>
        </If>

        <If when={errors().length > 0}>
          <View class="gap-0.5">
            <Each of={errors()} key={(error) => error}>
              {(error) => (
                <Text
                  testID="composer-context-error"
                  class="text-xs text-destructive"
                >
                  {error()}
                </Text>
              )}
            </Each>
          </View>
        </If>

        <Scroll style={{ maxHeight: 280 }} contentStyle={{ gap: 6 }}>
          <Each of={grouped()} key={(group) => group.kind}>
            {(group) => (
              <View class="gap-1">
                <Text class="px-1 text-[11px] font-medium text-muted-foreground">
                  {group().label}
                </Text>
                <Each
                  of={group().options}
                  key={(option) => `${option.kind}-${option.id}`}
                >
                  {(option) => {
                    const isActive = (): boolean =>
                      !option().disabled &&
                      activeOption()?.id === option().id &&
                      activeOption()?.kind === option().kind;
                    return (
                      <Button
                        testID={`composer-context-option-${option().kind}-${option().id}`}
                        onPress={() => props.onSelect(option())}
                        disabled={Boolean(option().disabled)}
                        role="option"
                        accessibilityLabel={`${composerContextKindLabel(option().kind)}：${option().name}`}
                        accessibilityState={{
                          selected: Boolean(option().selected),
                          disabled: Boolean(option().disabled),
                        }}
                        class={
                          isActive()
                            ? "w-full flex-row items-center gap-2 rounded-(--radius) bg-accent px-2 py-1.5 text-left active:bg-accent"
                            : option().selected
                              ? "w-full flex-row items-center gap-2 rounded-(--radius) bg-primary/10 px-2 py-1.5 text-left active:bg-primary/15"
                              : "w-full flex-row items-center gap-2 rounded-(--radius) px-2 py-1.5 text-left active:bg-muted disabled:opacity-50"
                        }
                      >
                        <View class="min-w-0 flex-1">
                          <Text
                            class="text-xs font-medium text-foreground"
                            style={{ numberOfLines: 1 }}
                          >
                            {option().name}
                          </Text>
                          <If
                            when={Boolean(
                              option().disabledReason || option().subtitle,
                            )}
                          >
                            <Text
                              class="text-[11px] text-muted-foreground"
                              style={{ numberOfLines: 1 }}
                            >
                              {option().disabledReason || option().subtitle}
                            </Text>
                          </If>
                        </View>
                        <If when={Boolean(option().selected)}>
                          <Text class="text-[10px] text-primary">已选</Text>
                        </If>
                      </Button>
                    );
                  }}
                </Each>
              </View>
            )}
          </Each>

          <If when={!loading() && grouped().length === 0}>
            <Text
              testID="composer-context-empty"
              class="px-1 py-2 text-xs text-muted-foreground"
              accessibilityLiveRegion="polite"
            >
              没有匹配的上下文
            </Text>
          </If>
        </Scroll>

        <If when={Boolean(props.onManageMcp)}>
          <Button
            testID="composer-context-manage-mcp"
            onPress={() => props.onManageMcp?.()}
            class="self-start rounded-(--radius) border border-border px-2 py-1 active:bg-muted"
          >
            <Text class="text-xs text-primary">管理连接器</Text>
          </Button>
        </If>

        <If when={Boolean(props.mention())}>
          <ComposerContextShortcuts
            enabledCount={enabledOptions().length}
            onMove={moveActive}
            onChoose={chooseActive}
            onDismiss={props.onDismiss}
          />
        </If>
      </View>
    </If>
  );
}

function attachmentTypeLabel(attachment: ChatAttachment): string {
  if (attachment.type === "image") return "图片";
  if (attachment.type === "file") return "文件库";
  if (attachment.type === "document") return "PDF / Office";
  if (attachment.type === "audio") return "音频";
  if (attachment.type === "video") return "视频";
  return "文本文件";
}

export function ComposerContextChips(props: ComposerContextChipsProps) {
  const selectedAgent = (): Agent | null => {
    const id = props.controller.selectedAgentId();
    if (!id) return null;
    return props.controller.agents().find((agent) => agent.id === id) ?? null;
  };
  const selectedKnowledge = (): Collection[] => {
    const ids = props.controller.selectedKnowledgeCollectionIds();
    return ids.flatMap((id) => {
      const collection = props.controller
        .collections()
        .find((item) => item.id === id);
      return collection ? [collection] : [];
    });
  };
  const selectedMcp = (): Array<{
    server: McpServer;
    connectionLabel: string;
    connectionId: string;
  }> => {
    const selected = props.controller.selectedMcpAccounts();
    return Object.entries(selected).flatMap(([serverId, connectionId]) => {
      const server = props.controller
        .mcpServers()
        .find((item) => item.id === serverId);
      if (!server) return [];
      const connection = server.oauth_connections?.find(
        (item) => item.id === connectionId,
      );
      return [
        {
          server,
          connectionLabel: connection?.label ?? connectionId,
          connectionId,
        },
      ];
    });
  };
  const hasChips = (): boolean =>
    Boolean(selectedAgent()) ||
    selectedKnowledge().length > 0 ||
    selectedMcp().length > 0 ||
    props.attachments().length > 0;

  return (
    <If when={hasChips()}>
      <View
        testID="composer-context-chip-rail"
        class="flex-row flex-wrap items-center gap-2 border-t border-border px-3 py-2"
      >
        <If when={selectedAgent()}>
          {(agent) => (
            <View
              testID={`composer-context-chip-agent-${agent()?.id}`}
              class="flex-row items-center gap-2 rounded-(--radius) border border-border bg-muted/40 px-2 py-1.5"
            >
              <View style={{ maxWidth: 180 }}>
                <Text class="text-xs text-foreground" style={{ numberOfLines: 1 }}>
                  Agent · {agent()?.name}
                </Text>
                <If when={!agent()?.enabled}>
                  <Text class="text-[10px] text-muted-foreground">已停用</Text>
                </If>
              </View>
              <Button
                testID={`composer-context-remove-agent-${agent()?.id}`}
                onPress={() => props.controller.onSelectAgent(null)}
                class="rounded-(--radius) px-1.5 py-0.5 active:bg-muted"
              >
                <Text class="text-xs text-destructive">移除</Text>
              </Button>
            </View>
          )}
        </If>

        <Each
          of={selectedKnowledge()}
          key={(collection) => collection.id}
        >
          {(collection) => (
            <View
              testID={`composer-context-chip-knowledge-${collection().id}`}
              class="flex-row items-center gap-2 rounded-(--radius) border border-border bg-muted/40 px-2 py-1.5"
            >
              <Text
                class="text-xs text-foreground"
                style={{ numberOfLines: 1, maxWidth: 180 }}
              >
                知识库 · {collection().name}
              </Text>
              <Button
                testID={`composer-context-remove-knowledge-${collection().id}`}
                onPress={() =>
                  props.controller.onToggleKnowledgeCollection(collection().id)
                }
                class="rounded-(--radius) px-1.5 py-0.5 active:bg-muted"
              >
                <Text class="text-xs text-destructive">移除</Text>
              </Button>
            </View>
          )}
        </Each>

        <Each of={selectedMcp()} key={(item) => item.server.id}>
          {(item) => (
            <View
              testID={`composer-context-chip-mcp-${item().server.id}`}
              class="flex-row items-center gap-2 rounded-(--radius) border border-border bg-muted/40 px-2 py-1.5"
            >
              <Text
                class="text-xs text-foreground"
                style={{ numberOfLines: 1, maxWidth: 200 }}
              >
                MCP · {item().server.name} · {item().connectionLabel}
              </Text>
              <Button
                testID={`composer-context-remove-mcp-${item().server.id}`}
                onPress={() =>
                  props.controller.onSelectMcpAccount(
                    item().server.id,
                    null,
                  )
                }
                class="rounded-(--radius) px-1.5 py-0.5 active:bg-muted"
              >
                <Text class="text-xs text-destructive">移除</Text>
              </Button>
            </View>
          )}
        </Each>

        <Each
          of={props.attachments()}
          key={(attachment, index) => `${attachment.name}-${index}`}
        >
          {(attachment, index) => (
            <View
              testID={`pending-attachment-${index()}`}
              class="flex-row items-center gap-2 rounded-(--radius) border border-border bg-muted/40 px-2 py-1.5"
            >
              <If
                when={
                  attachment().type === "image" &&
                  Boolean(attachment().url)
                }
              >
                <Image
                  src={attachment().url}
                  style={{ width: 36, height: 36, borderRadius: 4 }}
                />
              </If>
              <If
                when={
                  attachment().type === "file" &&
                  Boolean(attachment().fileId)
                }
              >
                <View
                  testID={`composer-context-chip-file-${attachment().fileId}`}
                  style={{ width: 1, height: 1 }}
                />
              </If>
              <View style={{ maxWidth: 180 }}>
                <Text class="text-xs text-foreground" style={{ numberOfLines: 1 }}>
                  {attachment().name}
                </Text>
                <Text class="text-[11px] text-muted-foreground">
                  {attachmentTypeLabel(attachment())}
                </Text>
              </View>
              <Button
                testID={
                  attachment().type === "file" && attachment().fileId
                    ? `composer-context-remove-file-${attachment().fileId}`
                    : `remove-attachment-${index()}`
                }
                onPress={() => props.onRemoveAttachment(index())}
                class="rounded-(--radius) px-1.5 py-0.5 active:bg-muted"
              >
                <Text class="text-xs text-destructive">移除</Text>
              </Button>
            </View>
          )}
        </Each>
      </View>
    </If>
  );
}
