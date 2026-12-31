import { Clipboard, Scroll, openUrl, signal, Text, token, View } from "nsh";
import { AlertDialog, Button, Checkbox, Input } from "nsh/base";

import {
  agentStorePublicUrl,
  createAgent,
  createAgentShare,
  deleteAgent,
  disconnectAgentActionOAuth,
  draftAgent,
  favoriteAgentStoreListing,
  getAgentStorePolicy,
  getAgentStoreAnalytics,
  getAgentStoreListingForAgent,
  importAgentActions,
  installAgentShare,
  installAgentStoreListing,
  installAgentTemplate,
  listAgentShares,
  listAgentVersions,
  listAgents,
  listAgentTemplates,
  listAgentStore,
  listCollections,
  publishAgentStoreListing,
  restoreAgentVersion,
  revokeAgentShare,
  startAgentActionOAuth,
  unfavoriteAgentStoreListing,
  unpublishAgentStoreListing,
  updateAgent,
} from "../api";
import type {
  Agent,
  AgentAction,
  AgentActionAuthType,
  AgentActionInput,
  AgentShare,
  AgentStoreAnalytics,
  AgentStoreCategory,
  AgentStoreListing,
  AgentTemplate,
  AgentVersion,
  Collection,
} from "../api";
import { apiBaseUrl } from "../config";
import { describeError } from "../format";
import { ModelSelect } from "./ModelSelect";

const fieldStyle = {
  paddingHorizontal: 10,
  paddingVertical: 8,
  borderWidth: 1,
  borderColor: token("input"),
  borderRadius: 8,
};

const AGENT_STORE_CATEGORIES: AgentStoreCategory[] = [
  "productivity",
  "writing",
  "research",
  "programming",
  "education",
  "lifestyle",
  "data",
  "sales",
  "other",
];

function agentStoreCategoryLabel(category: AgentStoreCategory | ""): string {
  switch (category) {
    case "productivity":
      return "效率";
    case "writing":
      return "写作";
    case "research":
      return "研究";
    case "programming":
      return "编程";
    case "education":
      return "教育";
    case "lifestyle":
      return "生活";
    case "data":
      return "数据";
    case "sales":
      return "销售";
    case "other":
      return "其他";
    default:
      return "全部";
  }
}

export function AgentsPanel() {
  const agents = signal<Agent[]>([]);
  const editingId = signal<string | null>(null);
  const name = signal("");
  const description = signal("");
  const model = signal("mock-model");
  const prompt = signal("");
  const tools = signal("");
  const skills = signal("");
  const budget = signal("");
  const starters = signal("");
  const selectedCollections = signal<string[]>([]);
  const enabled = signal(true);
  const openapi = signal("");
  const openapiBaseUrl = signal("");
  const actions = signal<AgentActionInput[]>([]);
  const actionAuthType = signal<AgentActionAuthType>("none");
  const actionAuthName = signal("");
  const actionAuthLocation = signal<"header" | "query">("header");
  const actionAuthSecret = signal("");
  const actionOAuthAuthorizationUrl = signal("");
  const actionOAuthTokenUrl = signal("");
  const actionOAuthClientId = signal("");
  const actionOAuthClientSecret = signal("");
  const actionOAuthScopes = signal("");
  const actionOAuthTokenExchangeMethod = signal<"default" | "basic">("default");
  const templates = signal<AgentTemplate[]>([]);
  const collections = signal<Collection[]>([]);
  const storeListings = signal<AgentStoreListing[]>([]);
  const storeBrowsingEnabled = signal(true);
  const storePublishingEnabled = signal(true);
  const storeQuery = signal("");
  const storeCategory = signal<AgentStoreCategory | "">("");
  const storeSort = signal<"popular" | "newest">("popular");
  const storeFavoritesOnly = signal(false);
  const storeMessage = signal<string | null>(null);
  const storeBusy = signal(false);
  const storeEditorAgentId = signal<string | null>(null);
  const storeEditorCategory = signal<AgentStoreCategory>("other");
  const storeEditorTags = signal("");
  const storeEditorPublished = signal(false);
  const storeAnalytics = signal<AgentStoreAnalytics | null>(null);
  const versions = signal<AgentVersion[]>([]);
  const versionAgentId = signal<string | null>(null);
  const shares = signal<AgentShare[]>([]);
  const shareAgentId = signal<string | null>(null);
  const createdSharePath = signal<string | null>(null);
  const createdShareToken = signal<string | null>(null);
  const installToken = signal("");
  const sharingBusy = signal(false);
  const message = signal<string | null>(null);
  const builderIdea = signal("");
  const builderMessage = signal<string | null>(null);
  const builderBusy = signal(false);
  const busy = signal(false);

  const load = async (): Promise<void> => {
    try {
      const [agentList, templateList, collectionList] = await Promise.all([
        listAgents(),
        listAgentTemplates(),
        listCollections(),
      ]);
      agents.set(agentList);
      templates.set(templateList);
      collections.set(collectionList);
      let browsing = true;
      let publishing = true;
      try {
        const policy = await getAgentStorePolicy();
        browsing = policy.browsing_enabled;
        publishing = policy.publishing_enabled;
      } catch {
        // Older gateways do not expose the policy endpoint.
      }
      storeBrowsingEnabled.set(browsing);
      storePublishingEnabled.set(publishing);
      storeListings.set(browsing ? await listAgentStore() : []);
    } catch (error) {
      message.set(describeError(error));
    }
  };

  const resetForm = (): void => {
    editingId.set(null);
    name.set("");
    description.set("");
    model.set("mock-model");
    prompt.set("");
    tools.set("");
    skills.set("");
    budget.set("");
    starters.set("");
    selectedCollections.set([]);
    enabled.set(true);
    openapi.set("");
    openapiBaseUrl.set("");
    actions.set([]);
    actionAuthType.set("none");
    actionAuthName.set("");
    actionAuthLocation.set("header");
    actionAuthSecret.set("");
    actionOAuthAuthorizationUrl.set("");
    actionOAuthTokenUrl.set("");
    actionOAuthClientId.set("");
    actionOAuthClientSecret.set("");
    actionOAuthScopes.set("");
    actionOAuthTokenExchangeMethod.set("default");
    builderIdea.set("");
    builderMessage.set(null);
  };

  const resetStoreEditor = (): void => {
    storeEditorAgentId.set(null);
    storeEditorCategory.set("other");
    storeEditorTags.set("");
    storeEditorPublished.set(false);
    storeAnalytics.set(null);
  };

  const loadStore = async (): Promise<void> => {
    if (!storeBrowsingEnabled()) return;
    storeBusy.set(true);
    try {
      const listings = await listAgentStore({
        q: storeQuery().trim() || undefined,
        category: storeCategory() || undefined,
        sort: storeSort(),
        favorites: storeFavoritesOnly() || undefined,
      });
      storeListings.set(listings);
    } catch (error) {
      storeMessage.set(describeError(error));
    } finally {
      storeBusy.set(false);
    }
  };

  const cycleStoreCategory = (): void => {
    storeCategory.update((value) => {
      if (!value) return AGENT_STORE_CATEGORIES[0];
      const index = AGENT_STORE_CATEGORIES.indexOf(value);
      return index >= AGENT_STORE_CATEGORIES.length - 1
        ? ""
        : AGENT_STORE_CATEGORIES[index + 1];
    });
  };

  const toggleStoreFavoritesFilter = (): void => {
    storeFavoritesOnly.update((value) => !value);
    void loadStore();
  };

  const cycleStoreEditorCategory = (): void => {
    storeEditorCategory.update((value) => {
      const index = AGENT_STORE_CATEGORIES.indexOf(value);
      return AGENT_STORE_CATEGORIES[(index + 1) % AGENT_STORE_CATEGORIES.length];
    });
  };

  const installStoreListing = async (
    listing: AgentStoreListing,
  ): Promise<void> => {
    storeMessage.set(null);
    storeBusy.set(true);
    try {
      const installed = await installAgentStoreListing(listing.id);
      agents.update((items) => {
        const existing = items.some((agent) => agent.id === installed.id);
        return existing
          ? items.map((agent) => (agent.id === installed.id ? installed : agent))
          : [installed, ...items];
      });
      storeMessage.set(`已安装 ${listing.name}`);
      await loadStore();
    } catch (error) {
      storeMessage.set(describeError(error));
    } finally {
      storeBusy.set(false);
    }
  };

  const toggleStoreFavorite = async (
    listing: AgentStoreListing,
  ): Promise<void> => {
    storeMessage.set(null);
    storeBusy.set(true);
    try {
      const result = listing.favorited
        ? await unfavoriteAgentStoreListing(listing.id)
        : await favoriteAgentStoreListing(listing.id);
      storeListings.update((items) =>
        items
          .map((item) =>
            item.id === listing.id
              ? { ...item, favorited: result.favorited }
              : item,
          )
          .filter(
            (item) => !storeFavoritesOnly() || item.favorited,
          ),
      );
      storeMessage.set(
        result.favorited ? `已收藏 ${listing.name}` : `已取消收藏 ${listing.name}`,
      );
    } catch (error) {
      storeMessage.set(describeError(error));
    } finally {
      storeBusy.set(false);
    }
  };

  const copyStoreLink = async (listing: AgentStoreListing): Promise<void> => {
    const url = agentStorePublicUrl(listing.id);
    try {
      const result = await Clipboard.writeText(url);
      storeMessage.set(
        result === "failed" ? "复制失败" : `已复制 ${listing.name} 的公开链接`,
      );
    } catch (error) {
      storeMessage.set(describeError(error));
    }
  };

  const openStoreEditor = async (agent: Agent): Promise<void> => {
    storeMessage.set(null);
    storeBusy.set(true);
    storeEditorAgentId.set(agent.id);
    try {
      const listing = await getAgentStoreListingForAgent(agent.id);
      storeEditorCategory.set(listing?.category ?? "other");
      storeEditorTags.set((listing?.tags ?? []).join(", "));
      storeEditorPublished.set(Boolean(listing?.published));
      storeAnalytics.set(
        listing?.published
          ? await getAgentStoreAnalytics(agent.id, 7)
          : null,
      );
    } catch (error) {
      storeMessage.set(describeError(error));
    } finally {
      storeBusy.set(false);
    }
  };

  const saveStoreListing = async (): Promise<void> => {
    const agentId = storeEditorAgentId();
    if (!agentId) return;
    storeMessage.set(null);
    storeBusy.set(true);
    try {
      const tags = storeEditorTags()
        .split(/[\s,]+/)
        .map((tag) => tag.trim())
        .filter(
          (tag, index, all) =>
            tag.length > 0 && all.indexOf(tag) === index,
        );
      const listing = await publishAgentStoreListing(agentId, {
        category: storeEditorCategory(),
        tags,
      });
      storeEditorPublished.set(listing.published);
      storeAnalytics.set(await getAgentStoreAnalytics(agentId, 7));
      storeMessage.set(`已发布 ${listing.name} 到 Agent Store`);
      await loadStore();
    } catch (error) {
      storeMessage.set(describeError(error));
    } finally {
      storeBusy.set(false);
    }
  };

  const unpublishStoreListing = async (): Promise<void> => {
    const agentId = storeEditorAgentId();
    if (!agentId) return;
    storeMessage.set(null);
    storeBusy.set(true);
    try {
      await unpublishAgentStoreListing(agentId);
      storeEditorPublished.set(false);
      storeAnalytics.set(null);
      storeMessage.set("已从 Agent Store 下架");
      await loadStore();
    } catch (error) {
      storeMessage.set(describeError(error));
    } finally {
      storeBusy.set(false);
    }
  };

  const startEdit = (agent: Agent): void => {
    editingId.set(agent.id);
    name.set(agent.name);
    description.set(agent.description ?? "");
    model.set(agent.model);
    prompt.set(agent.system_prompt ?? "");
    tools.set(agent.tools.join(", "));
    skills.set(agent.skills.join(", "));
    const currentBudget = agent.budget;
    budget.set(
      currentBudget &&
        typeof currentBudget === "object" &&
        Object.keys(currentBudget as Record<string, unknown>).length > 0
        ? JSON.stringify(currentBudget)
        : "",
    );
    starters.set((agent.conversation_starters ?? []).join("\n"));
    selectedCollections.set([...(agent.knowledge_collection_ids ?? [])]);
    enabled.set(agent.enabled);
    actions.set(
      (agent.actions ?? []).map((action) => ({
        name: action.name,
        description: action.description,
        method: action.method,
        url: action.url,
        parameters: action.parameters,
        request_body: action.request_body,
        request_body_required: action.request_body_required,
        auth_type: action.auth_type,
        auth_name: action.auth_name ?? undefined,
        auth_location: action.auth_location ?? undefined,
        oauth_authorization_url: action.oauth_authorization_url ?? undefined,
        oauth_token_url: action.oauth_token_url ?? undefined,
        oauth_client_id: action.oauth_client_id ?? undefined,
        oauth_scopes: action.oauth_scopes ?? [],
        oauth_token_exchange_method: action.oauth_token_exchange_method ?? undefined,
      })),
    );
    const firstAction = agent.actions?.[0];
    actionAuthType.set(firstAction?.auth_type ?? "none");
    actionAuthName.set(firstAction?.auth_name ?? "");
    actionAuthLocation.set(firstAction?.auth_location ?? "header");
    actionAuthSecret.set("");
    actionOAuthAuthorizationUrl.set(firstAction?.oauth_authorization_url ?? "");
    actionOAuthTokenUrl.set(firstAction?.oauth_token_url ?? "");
    actionOAuthClientId.set(firstAction?.oauth_client_id ?? "");
    actionOAuthClientSecret.set("");
    actionOAuthScopes.set((firstAction?.oauth_scopes ?? []).join(" "));
    actionOAuthTokenExchangeMethod.set(
      firstAction?.oauth_token_exchange_method ?? "default",
    );
    openapi.set("");
    openapiBaseUrl.set("");
  };

  const parseOpenApi = async (): Promise<void> => {
    const raw = openapi().trim();
    if (!raw) return;
    message.set(null);
    busy.set(true);
    try {
      let document: unknown = raw;
      try {
        document = JSON.parse(raw) as unknown;
      } catch {
        document = raw;
      }
      const parsed = await importAgentActions(
        document,
        openapiBaseUrl().trim() || undefined,
      );
      actions.set(parsed);
      message.set(`已解析 ${parsed.length} 个 Action`);
    } catch (error) {
      message.set(describeError(error));
    } finally {
      busy.set(false);
    }
  };

  const cycleActionAuth = (): void => {
    actionAuthType.update((value) =>
      value === "none"
        ? "bearer"
        : value === "bearer"
          ? "api_key"
          : value === "api_key"
            ? "oauth"
            : "none",
    );
  };

  const toggleCollection = (id: string, checked: boolean): void => {
    selectedCollections.update((items) =>
      checked
        ? items.includes(id)
          ? items
          : [...items, id]
        : items.filter((item) => item !== id),
    );
  };

  const save = async (): Promise<void> => {
    if (!name().trim() || !model().trim()) return;
    message.set(null);
    busy.set(true);
    try {
      let parsedBudget: unknown;
      if (budget().trim()) {
        parsedBudget = JSON.parse(budget());
      }
      const input = {
        name: name().trim(),
        description: description().trim() || undefined,
        model: model().trim(),
        system_prompt: prompt().trim() || undefined,
        tools: tools()
          .split(/[\s,]+/)
          .map((item) => item.trim())
          .filter(Boolean),
        skills: skills()
          .split(/[\s,]+/)
          .map((item) => item.trim())
          .filter(Boolean),
        budget: parsedBudget,
        conversation_starters: starters()
          .split("\n")
          .map((item) => item.trim())
          .filter(Boolean),
        knowledge_collection_ids: selectedCollections(),
        actions: actions().map((action) => {
          const authType = actionAuthType();
          const usesStaticSecret =
            authType === "bearer" || authType === "api_key";
          return {
            ...action,
            auth_type: authType,
            auth_name:
              authType === "api_key"
                ? actionAuthName().trim() || undefined
                : undefined,
            auth_location:
              authType === "api_key" ? actionAuthLocation() : undefined,
            auth_secret: usesStaticSecret
              ? actionAuthSecret().trim() || undefined
              : undefined,
            clear_auth_secret: !usesStaticSecret,
            oauth_authorization_url:
              authType === "oauth"
                ? actionOAuthAuthorizationUrl().trim() || undefined
                : undefined,
            oauth_token_url:
              authType === "oauth"
                ? actionOAuthTokenUrl().trim() || undefined
                : undefined,
            oauth_client_id:
              authType === "oauth"
                ? actionOAuthClientId().trim() || undefined
                : undefined,
            oauth_client_secret:
              authType === "oauth"
                ? actionOAuthClientSecret().trim() || undefined
                : undefined,
            oauth_scopes:
              authType === "oauth"
                ? actionOAuthScopes()
                    .split(/[\s,]+/)
                    .map((scope) => scope.trim())
                    .filter(
                      (scope, index, all) =>
                        scope.length > 0 && all.indexOf(scope) === index,
                    )
                : [],
            oauth_token_exchange_method:
              authType === "oauth"
                ? actionOAuthTokenExchangeMethod()
                : undefined,
            clear_oauth_client_secret: authType !== "oauth",
          };
        }),
      };
      const id = editingId();
      if (id) {
        const updated = await updateAgent(id, { ...input, enabled: enabled() });
        agents.update((items) =>
          items.map((item) => (item.id === id ? updated : item)),
        );
        if (versionAgentId() === id) {
          versions.set(await listAgentVersions(id));
        }
      } else {
        const created = await createAgent(input);
        agents.update((items) => [created, ...items]);
      }
      resetForm();
    } catch (error) {
      message.set(describeError(error));
    } finally {
      busy.set(false);
    }
  };

  const connectActionOAuth = async (
    agent: Agent,
    action: AgentAction,
  ): Promise<void> => {
    message.set(null);
    busy.set(true);
    try {
      const start = await startAgentActionOAuth(agent.id, action.name);
      await openUrl(start.authorization_url);
      message.set("请在浏览器完成当前账号授权，然后刷新 Agent 列表");
    } catch (error) {
      message.set(describeError(error));
    } finally {
      busy.set(false);
    }
  };

  const disconnectActionOAuth = async (
    agent: Agent,
    action: AgentAction,
  ): Promise<void> => {
    message.set(null);
    busy.set(true);
    try {
      const updated = await disconnectAgentActionOAuth(agent.id, action.name);
      agents.update((items) =>
        items.map((item) => (item.id === updated.id ? updated : item)),
      );
      message.set(`已断开 ${action.name} 的当前账号 OAuth`);
    } catch (error) {
      message.set(describeError(error));
    } finally {
      busy.set(false);
    }
  };

  const installTemplate = async (template: AgentTemplate): Promise<void> => {
    message.set(null);
    busy.set(true);
    try {
      const installed = await installAgentTemplate(template.id);
      agents.update((items) => [...installed, ...items]);
    } catch (error) {
      message.set(describeError(error));
    } finally {
      busy.set(false);
    }
  };

  const showVersions = async (agent: Agent): Promise<void> => {
    message.set(null);
    try {
      versions.set(await listAgentVersions(agent.id));
      versionAgentId.set(agent.id);
    } catch (error) {
      message.set(describeError(error));
    }
  };

  const restoreVersion = async (agentId: string, version: number): Promise<void> => {
    message.set(null);
    busy.set(true);
    try {
      const restored = await restoreAgentVersion(agentId, version);
      agents.update((items) =>
        items.map((item) => (item.id === agentId ? restored : item)),
      );
      versions.set(await listAgentVersions(agentId));
    } catch (error) {
      message.set(describeError(error));
    } finally {
      busy.set(false);
    }
  };

  const showShares = async (agent: Agent): Promise<void> => {
    message.set(null);
    createdSharePath.set(null);
    createdShareToken.set(null);
    try {
      shares.set(await listAgentShares(agent.id));
      shareAgentId.set(agent.id);
    } catch (error) {
      message.set(describeError(error));
    }
  };

  const generateShare = async (agentId: string): Promise<void> => {
    message.set(null);
    sharingBusy.set(true);
    try {
      const created = await createAgentShare(agentId);
      createdSharePath.set(created.path);
      createdShareToken.set(created.token);
      shares.set(await listAgentShares(agentId));
    } catch (error) {
      message.set(describeError(error));
    } finally {
      sharingBusy.set(false);
    }
  };

  const copyShare = async (): Promise<void> => {
    const path = createdSharePath();
    const value = path ? `${apiBaseUrl()}${path}` : createdShareToken();
    if (!value) return;
    const result = await Clipboard.writeText(value);
    message.set(result === "failed" ? "复制失败" : "分享链接已复制");
  };

  const revokeShare = async (share: AgentShare): Promise<void> => {
    const result = await AlertDialog.show({
      closeOnBackdropPress: true,
      title: "撤销分享链接？",
      description: "撤销后，其他用户将无法查看或安装这个 Agent。",
      actions: [
        { id: "cancel", label: "取消", role: "cancel" },
        { id: "revoke", label: "撤销", role: "destructive" },
      ],
    });
    if (result.action !== "revoke") return;
    const agentId = shareAgentId();
    if (!agentId) return;
    try {
      await revokeAgentShare(share.id);
      shares.set(await listAgentShares(agentId));
      createdSharePath.set(null);
      createdShareToken.set(null);
    } catch (error) {
      message.set(describeError(error));
    }
  };

  const installShared = async (): Promise<void> => {
    const token = installToken().trim();
    if (!token) return;
    message.set(null);
    sharingBusy.set(true);
    try {
      const installed = await installAgentShare(token);
      agents.update((items) => [installed, ...items]);
      installToken.set("");
      message.set("已安装共享 Agent");
    } catch (error) {
      message.set(describeError(error));
    } finally {
      sharingBusy.set(false);
    }
  };

  const remove = async (agent: Agent): Promise<void> => {
    const result = await AlertDialog.show({
      closeOnBackdropPress: true,
      title: "删除 Agent？",
      description: agent.name,
      actions: [
        { id: "cancel", label: "取消", role: "cancel" },
        { id: "delete", label: "删除", role: "destructive" },
      ],
    });
    if (result.action !== "delete") return;
    try {
      await deleteAgent(agent.id);
      agents.update((items) => items.filter((item) => item.id !== agent.id));
    } catch (error) {
      message.set(describeError(error));
    }
  };

  const generateDraft = async (): Promise<void> => {
    const idea = builderIdea().trim();
    if (!idea) return;
    builderMessage.set(null);
    builderBusy.set(true);
    try {
      const draft = await draftAgent({
        description: idea,
        model: model().trim() || undefined,
      });
      name.set(draft.name);
      description.set(draft.description);
      prompt.set(draft.system_prompt);
      starters.set(draft.conversation_starters.join("\n"));
      if (draft.model.trim()) model.set(draft.model.trim());
      builderMessage.set("草稿已生成，可继续修改后保存");
    } catch (error) {
      builderMessage.set(describeError(error));
    } finally {
      builderBusy.set(false);
    }
  };

  void load();

  return (
    <Scroll style={{ flex: 1 }} contentStyle={{ padding: 20, gap: 16 }}>
      <View class="gap-2 rounded-(--radius) border border-border p-3">
        <Text class="text-sm font-medium text-foreground">
          {editingId() ? "编辑 Agent" : "新建 Agent"}
        </Text>
        <View class="gap-2 rounded-(--radius) border border-border p-2">
          <Text class="text-xs font-medium text-muted-foreground">
            AI 草稿
          </Text>
          <Input
            testID="agent-builder-idea"
            value={builderIdea()}
            onChange={({ value }) => builderIdea.set(value)}
            placeholder="描述用途，例如：帮助研究员查找并总结论文"
            multiline
            style={{ ...fieldStyle, minHeight: 64 }}
          />
          <Button
            testID="agent-builder-draft"
            disabled={builderBusy() || !builderIdea().trim()}
            onPress={() => {
              void generateDraft();
            }}
            class="items-center rounded-(--radius) bg-primary px-3 py-2 active:bg-primary/90 disabled:opacity-50"
          >
            <Text class="text-sm text-primary-foreground">
              {builderBusy() ? "生成中…" : "生成 Agent 草稿"}
            </Text>
          </Button>
          <If when={builderMessage()}>
            {(text) => (
              <Text testID="agent-builder-message" class="text-xs text-muted-foreground">
                {text()}
              </Text>
            )}
          </If>
        </View>
        <Input
          testID="agent-name-input"
          value={name()}
          onChange={({ value }) => name.set(value)}
          placeholder="名称（如 researcher）"
          style={fieldStyle}
        />
        <Input
          testID="agent-description-input"
          value={description()}
          onChange={({ value }) => description.set(value)}
          placeholder="描述（可选）"
          style={fieldStyle}
        />
        <Input
          testID="agent-tools-input"
          value={tools()}
          onChange={({ value }) => tools.set(value)}
          placeholder="工具白名单（逗号分隔）"
          autoCapitalize="none"
          autoCorrect={false}
          style={fieldStyle}
        />
        <Input
          testID="agent-skills-input"
          value={skills()}
          onChange={({ value }) => skills.set(value)}
          placeholder="Skill 白名单（逗号分隔）"
          autoCapitalize="none"
          autoCorrect={false}
          style={fieldStyle}
        />
        <Input
          testID="agent-budget-input"
          value={budget()}
          onChange={({ value }) => budget.set(value)}
          placeholder='预算 JSON（如 {"max_steps":0}，0 为不限制）'
          autoCapitalize="none"
          autoCorrect={false}
          style={fieldStyle}
        />
        <ModelSelect
          testID="agent-model-input"
          value={model}
          onChange={(value) => model.set(value)}
          accessibilityLabel="Agent 模型"
        />
        <Input
          testID="agent-prompt-input"
          value={prompt()}
          onChange={({ value }) => prompt.set(value)}
          placeholder="系统提示（可选）"
          style={fieldStyle}
        />
        <Input
          testID="agent-starters-input"
          value={starters()}
          onChange={({ value }) => starters.set(value)}
          placeholder="对话开场白（每行一条，最多 6 条）"
          multiline
          style={{ ...fieldStyle, minHeight: 72 }}
        />
        <View class="gap-2 rounded-(--radius) border border-border p-2">
          <Text class="text-xs font-medium text-muted-foreground">
            HTTP Actions · OpenAPI 3 JSON / YAML
          </Text>
          <Input
            testID="agent-openapi-base-url"
            value={openapiBaseUrl()}
            onChange={({ value }) => openapiBaseUrl.set(value)}
            placeholder="Base URL（可覆盖 servers[0].url）"
            autoCapitalize="none"
            autoCorrect={false}
            style={fieldStyle}
          />
          <Input
            testID="agent-openapi-input"
            value={openapi()}
            onChange={({ value }) => openapi.set(value)}
            placeholder="粘贴 OpenAPI 3 JSON / YAML（支持本地 $ref）"
            multiline
            autoCapitalize="none"
            autoCorrect={false}
            style={{ ...fieldStyle, minHeight: 96 }}
          />
          <Button
            testID="agent-openapi-import"
            onPress={() => {
              void parseOpenApi();
            }}
            disabled={busy() || !openapi().trim()}
            class="items-center rounded-(--radius) border border-border px-3 py-2 active:bg-muted disabled:opacity-50"
          >
            <Text class="text-sm text-foreground">解析 OpenAPI</Text>
          </Button>
          <View class="flex-row items-center gap-2">
            <Button
              testID="agent-action-auth-type"
              onPress={cycleActionAuth}
              class="rounded-(--radius) border border-border px-2 py-1.5 active:bg-muted"
            >
              <Text class="text-xs text-foreground">
                鉴权：
                {actionAuthType() === "none"
                  ? "无"
                  : actionAuthType() === "bearer"
                    ? "Bearer"
                    : actionAuthType() === "api_key"
                      ? "API Key"
                      : "OAuth 2.1"}
              </Text>
            </Button>
            <If when={actionAuthType() === "api_key"}>
              <Input
                testID="agent-action-auth-name"
                value={actionAuthName()}
                onChange={({ value }) => actionAuthName.set(value)}
                placeholder="Header 名，如 X-API-Key"
                autoCapitalize="none"
                autoCorrect={false}
                style={{ ...fieldStyle, flex: 1 }}
              />
              <Button
                testID="agent-action-auth-location"
                onPress={() =>
                  actionAuthLocation.update((value) =>
                    value === "header" ? "query" : "header",
                  )
                }
                class="rounded-(--radius) border border-border px-2 py-1.5 active:bg-muted"
              >
                <Text class="text-xs text-foreground">
                  {actionAuthLocation() === "header" ? "Header" : "Query"}
                </Text>
              </Button>
            </If>
          </View>
          <If
            when={
              actionAuthType() === "bearer" ||
              actionAuthType() === "api_key"
            }
          >
            <Input
              testID="agent-action-auth-secret"
              value={actionAuthSecret()}
              onChange={({ value }) => actionAuthSecret.set(value)}
              placeholder="Action 密钥（编辑时留空表示保留）"
              autoCapitalize="none"
              autoCorrect={false}
              style={fieldStyle}
            />
          </If>
          <If when={actionAuthType() === "oauth"}>
            <Input
              testID="agent-action-oauth-authorization-url"
              value={actionOAuthAuthorizationUrl()}
              onChange={({ value }) => actionOAuthAuthorizationUrl.set(value)}
              placeholder="Authorization URL"
              autoCapitalize="none"
              autoCorrect={false}
              style={fieldStyle}
            />
            <Input
              testID="agent-action-oauth-token-url"
              value={actionOAuthTokenUrl()}
              onChange={({ value }) => actionOAuthTokenUrl.set(value)}
              placeholder="Token URL"
              autoCapitalize="none"
              autoCorrect={false}
              style={fieldStyle}
            />
            <Input
              testID="agent-action-oauth-client-id"
              value={actionOAuthClientId()}
              onChange={({ value }) => actionOAuthClientId.set(value)}
              placeholder="OAuth Client ID"
              autoCapitalize="none"
              autoCorrect={false}
              style={fieldStyle}
            />
            <Input
              testID="agent-action-oauth-client-secret"
              value={actionOAuthClientSecret()}
              onChange={({ value }) => actionOAuthClientSecret.set(value)}
              placeholder="Client Secret（编辑时留空表示保留）"
              autoCapitalize="none"
              autoCorrect={false}
              style={fieldStyle}
            />
            <Input
              testID="agent-action-oauth-scopes"
              value={actionOAuthScopes()}
              onChange={({ value }) => actionOAuthScopes.set(value)}
              placeholder="Scopes（空格分隔，可选）"
              autoCapitalize="none"
              autoCorrect={false}
              style={fieldStyle}
            />
            <Button
              testID="agent-action-oauth-token-method"
              onPress={() =>
                actionOAuthTokenExchangeMethod.update((value) =>
                  value === "default" ? "basic" : "default",
                )
              }
              class="self-start rounded-(--radius) border border-border px-2 py-1.5 active:bg-muted"
            >
              <Text class="text-xs text-foreground">
                Token 交换：
                {actionOAuthTokenExchangeMethod() === "default"
                  ? "Default"
                  : "Basic Auth"}
              </Text>
            </Button>
          </If>
          <Each of={actions()} key={(action, index) => `${action.name}-${index}`}>
            {(action, index) => (
              <View class="flex-row items-center gap-2 rounded-(--radius) bg-muted p-2">
                <View class="flex-1">
                  <Text class="text-xs text-foreground">
                    {action().method} · {action().name}
                  </Text>
                  <Text
                    class="text-xs text-muted-foreground"
                    style={{ numberOfLines: 1 }}
                  >
                    {action().url}
                  </Text>
                </View>
                <Button
                  testID={`agent-action-remove-${index()}`}
                  onPress={() =>
                    actions.update((items) =>
                      items.filter((_, itemIndex) => itemIndex !== index()),
                    )
                  }
                  class="rounded-(--radius) px-2 py-1 active:bg-background"
                >
                  <Text class="text-xs text-destructive">移除</Text>
                </Button>
              </View>
            )}
          </Each>
        </View>
        <If when={collections().length > 0}>
          <View class="gap-1">
            <Text class="text-xs font-medium text-muted-foreground">知识集合</Text>
            <Each of={collections()} key={(collection) => collection.id}>
              {(collection) => (
                <Checkbox
                  testID={`agent-collection-${collection().id}`}
                  checked={selectedCollections().includes(collection().id)}
                  onChange={({ checked }) =>
                    toggleCollection(collection().id, checked)
                  }
                  class="flex-row items-center gap-2 py-1"
                  indicatorClass="h-4 w-4 items-center justify-center rounded border border-input checked:border-primary checked:bg-primary"
                  indicator={
                    <Text class="text-xs text-primary-foreground">✓</Text>
                  }
                >
                  <Text class="flex-1 text-sm text-foreground">
                    {collection().name}
                  </Text>
                </Checkbox>
              )}
            </Each>
          </View>
        </If>
        <If when={editingId()}>
          <Checkbox
            testID="agent-enabled"
            checked={enabled()}
            onChange={({ checked }) => enabled.set(checked)}
            class="flex-row items-center gap-2 py-1"
            indicatorClass="h-4 w-4 items-center justify-center rounded border border-input checked:border-primary checked:bg-primary"
            indicator={<Text class="text-xs text-primary-foreground">✓</Text>}
          >
            <Text class="text-sm text-foreground">启用 Agent</Text>
          </Checkbox>
        </If>
        <Button
          testID="agent-create"
          onPress={() => {
            void save();
          }}
          disabled={busy() || !name().trim() || !model().trim()}
          class="items-center rounded-(--radius) bg-primary px-3 py-2 active:bg-primary/90 disabled:opacity-50"
        >
          <Text class="text-sm text-primary-foreground">
            {editingId() ? "保存修改" : "创建"}
          </Text>
        </Button>
        <If when={editingId()}>
          <Button
            testID="agent-cancel-edit"
            onPress={resetForm}
            class="items-center rounded-(--radius) border border-border px-3 py-2 active:bg-muted"
          >
            <Text class="text-sm text-foreground">取消编辑</Text>
          </Button>
        </If>
        <If when={message()}>
          {(text) => (
            <Text testID="agent-error" class="text-xs text-destructive">
              {text()}
            </Text>
          )}
        </If>
      </View>

      <If when={storeEditorAgentId() && storePublishingEnabled()}>
        {(agentId) => (
          <View class="gap-2 rounded-(--radius) border border-border p-3">
            <Text class="text-sm font-medium text-foreground">
              Agent Store 发布设置
            </Text>
            <Text class="text-xs text-muted-foreground">{agentId()}</Text>
            <View class="flex-row items-center gap-2">
              <Button
                testID="agent-store-editor-category"
                onPress={cycleStoreEditorCategory}
                class="rounded-(--radius) border border-border px-2 py-1.5 active:bg-muted"
              >
                <Text class="text-xs text-foreground">
                  分类：{agentStoreCategoryLabel(storeEditorCategory())}
                </Text>
              </Button>
              <Input
                testID="agent-store-editor-tags"
                value={storeEditorTags()}
                onChange={({ value }) => storeEditorTags.set(value)}
                placeholder="标签（逗号分隔，最多 8 个）"
                autoCapitalize="none"
                autoCorrect={false}
                style={{ ...fieldStyle, flex: 1 }}
              />
            </View>
            <View class="flex-row items-center gap-2">
              <Button
                testID="agent-store-publish"
                disabled={storeBusy()}
                onPress={() => {
                  void saveStoreListing();
                }}
                class="rounded-(--radius) bg-primary px-3 py-1.5 active:bg-primary/90 disabled:opacity-50"
              >
                <Text class="text-xs text-primary-foreground">
                  {storeEditorPublished() ? "更新发布" : "发布"}
                </Text>
              </Button>
              <If when={storeEditorPublished()}>
                <Button
                  testID="agent-store-unpublish"
                  disabled={storeBusy()}
                  onPress={() => {
                    void unpublishStoreListing();
                  }}
                  class="rounded-(--radius) border border-border px-3 py-1.5 active:bg-muted disabled:opacity-50"
                >
                  <Text class="text-xs text-destructive">下架</Text>
                </Button>
              </If>
              <Button
                testID="agent-store-editor-close"
                onPress={resetStoreEditor}
                class="rounded-(--radius) border border-border px-3 py-1.5 active:bg-muted"
              >
                <Text class="text-xs text-foreground">关闭</Text>
              </Button>
            </View>
            <If when={storeAnalytics()}>
              {(analytics) => (
                <View class="gap-1 rounded-(--radius) bg-muted/40 p-2">
                  <Text
                    testID="agent-store-analytics-total"
                    class="text-xs font-medium text-foreground"
                  >
                    累计 {analytics().installs_total} 次安装 ·{" "}
                    {analytics().runs_total} 次运行
                  </Text>
                  <Each
                    of={analytics().daily}
                    key={(day) => day.day}
                  >
                    {(day) => (
                      <Text class="text-[11px] text-muted-foreground">
                        {day().day.slice(5)} · 安装 {day().installs} · 运行{" "}
                        {day().runs}
                      </Text>
                    )}
                  </Each>
                </View>
              )}
            </If>
          </View>
        )}
      </If>

      <If when={storeBrowsingEnabled()}>
        <View class="gap-2 rounded-(--radius) border border-border p-3">
        <View class="flex-row items-center justify-between gap-2">
          <Text class="flex-1 text-sm font-medium text-foreground">
            Agent Store
          </Text>
          <Button
            testID="agent-store-refresh"
            disabled={storeBusy()}
            onPress={() => {
              void loadStore();
            }}
            class="rounded-(--radius) border border-border px-2 py-1 active:bg-muted disabled:opacity-50"
          >
            <Text class="text-xs text-foreground">刷新</Text>
          </Button>
        </View>
        <View class="flex-row items-center gap-2">
          <Input
            testID="agent-store-search"
            value={storeQuery()}
            onChange={({ value }) => storeQuery.set(value)}
            placeholder="搜索名称、描述、作者或标签"
            autoCapitalize="none"
            autoCorrect={false}
            style={{ ...fieldStyle, flex: 1 }}
          />
          <Button
            testID="agent-store-search-button"
            disabled={storeBusy()}
            onPress={() => {
              void loadStore();
            }}
            class="rounded-(--radius) bg-primary px-3 py-2 active:bg-primary/90 disabled:opacity-50"
          >
            <Text class="text-xs text-primary-foreground">搜索</Text>
          </Button>
        </View>
        <View class="flex-row items-center gap-2">
          <Button
            testID="agent-store-category-filter"
            onPress={cycleStoreCategory}
            class="rounded-(--radius) border border-border px-2 py-1.5 active:bg-muted"
          >
            <Text class="text-xs text-foreground">
              分类：{agentStoreCategoryLabel(storeCategory())}
            </Text>
          </Button>
          <Button
            testID="agent-store-sort"
            onPress={() =>
              storeSort.update((value) =>
                value === "popular" ? "newest" : "popular",
              )
            }
            class="rounded-(--radius) border border-border px-2 py-1.5 active:bg-muted"
          >
            <Text class="text-xs text-foreground">
              排序：{storeSort() === "popular" ? "热门" : "最新"}
            </Text>
          </Button>
          <Button
            testID="agent-store-favorites-filter"
            onPress={toggleStoreFavoritesFilter}
            class={
              storeFavoritesOnly()
                ? "rounded-(--radius) bg-primary/10 px-2 py-1.5 active:bg-primary/20"
                : "rounded-(--radius) border border-border px-2 py-1.5 active:bg-muted"
            }
          >
            <Text class="text-xs text-foreground">
              {storeFavoritesOnly() ? "仅看收藏" : "全部"}
            </Text>
          </Button>
        </View>
        <If when={storeMessage()}>
          {(text) => (
            <Text testID="agent-store-message" class="text-xs text-muted-foreground">
              {text()}
            </Text>
          )}
        </If>
        <Each of={storeListings()} key={(listing) => listing.id}>
          {(listing) => (
            <View class="gap-1 border-b border-border py-2">
              <View class="flex-row items-center gap-2">
                <View class="flex-1">
                  <Text class="text-sm text-foreground">{listing().name}</Text>
                  <Text class="text-xs text-muted-foreground">
                    {listing().creator_name}
                    {listing().creator_domain_verified ? " · 已验证" : ""} ·{" "}
                    {agentStoreCategoryLabel(listing().category)} · v
                    {listing().version}
                  </Text>
                </View>
                <Button
                  testID={`agent-store-favorite-${listing().id}`}
                  disabled={storeBusy()}
                  onPress={() => {
                    void toggleStoreFavorite(listing());
                  }}
                  class={
                    listing().favorited
                      ? "rounded-(--radius) bg-primary/10 px-2 py-1 active:bg-primary/20 disabled:opacity-50"
                      : "rounded-(--radius) border border-border px-2 py-1 active:bg-muted disabled:opacity-50"
                  }
                >
                  <Text class="text-xs text-foreground">
                    {listing().favorited ? "已收藏" : "收藏"}
                  </Text>
                </Button>
                <Button
                  testID={`agent-store-install-${listing().id}`}
                  disabled={storeBusy() || listing().installed}
                  onPress={() => {
                    void installStoreListing(listing());
                  }}
                  class="rounded-(--radius) bg-primary/10 px-2 py-1 active:bg-primary/20 disabled:opacity-50"
                >
                  <Text class="text-xs text-primary">
                    {listing().installed ? "已安装" : "安装"}
                  </Text>
                </Button>
              </View>
              <Text
                class="text-xs text-muted-foreground"
                style={{ numberOfLines: 2 }}
              >
                {listing().description}
              </Text>
              <Text class="text-xs text-muted-foreground">
                {listing().install_count} 次安装 · {listing().run_count} 次运行
                {listing().creator_domain
                  ? ` · ${listing().creator_domain}`
                  : ""}
                {listing().tags.length
                  ? ` · ${listing().tags.join(", ")}`
                  : ""}
                {listing().actions.length
                  ? ` · ${listing().actions.length} 个 Actions`
                  : ""}
              </Text>
              <View class="flex-row items-center gap-2">
                <Button
                  testID={`agent-store-copy-${listing().id}`}
                  onPress={() => {
                    void copyStoreLink(listing());
                  }}
                  class="rounded-(--radius) border border-border px-2 py-1 active:bg-muted"
                >
                  <Text class="text-xs text-foreground">复制链接</Text>
                </Button>
                <Button
                  testID={`agent-store-open-${listing().id}`}
                  onPress={() => {
                    void openUrl(agentStorePublicUrl(listing().id)).catch(() => {});
                  }}
                  class="rounded-(--radius) border border-border px-2 py-1 active:bg-muted"
                >
                  <Text class="text-xs text-foreground">打开公开页</Text>
                </Button>
              </View>
            </View>
          )}
        </Each>
        <If when={!storeBusy() && storeListings().length === 0}>
          <Text class="text-xs text-muted-foreground">没有匹配的 Agent</Text>
        </If>
        </View>
      </If>

      <View class="gap-2 rounded-(--radius) border border-border p-3">
        <Text class="text-sm font-medium text-foreground">团队模板</Text>
        <Each of={templates()} key={(template) => template.id}>
          {(template) => (
            <View class="gap-1">
              <View class="flex-row items-center gap-2">
                <View class="flex-1">
                  <Text class="text-sm text-foreground">{template().name}</Text>
                  <Text class="text-xs text-muted-foreground">
                    {template().agents.map((item) => item.name).join(" · ")}
                  </Text>
                </View>
                <Button
                  testID={`agent-template-${template().id}`}
                  onPress={() => {
                    void installTemplate(template());
                  }}
                  disabled={busy()}
                  class="rounded-(--radius) bg-primary/10 px-2 py-1 active:bg-primary/20 disabled:opacity-50"
                >
                  <Text class="text-xs text-primary">安装</Text>
                </Button>
              </View>
            </View>
          )}
        </Each>
      </View>

      <View class="gap-2 rounded-(--radius) border border-border p-3">
        <Text class="text-sm font-medium text-foreground">安装共享 Agent</Text>
        <Input
          testID="agent-install-token"
          value={installToken()}
          onChange={({ value }) => installToken.set(value)}
          placeholder="粘贴分享 token"
          autoCapitalize="none"
          autoCorrect={false}
          style={fieldStyle}
        />
        <Button
          testID="agent-install"
          disabled={sharingBusy() || !installToken().trim()}
          onPress={() => {
            void installShared();
          }}
          class="items-center rounded-(--radius) bg-primary px-3 py-2 active:bg-primary/90 disabled:opacity-50"
        >
          <Text class="text-sm text-primary-foreground">安装</Text>
        </Button>
      </View>

      <If when={versionAgentId()}>
        {(agentId) => (
          <View class="gap-2 rounded-(--radius) border border-border p-3">
            <Text class="text-sm font-medium text-foreground">版本历史</Text>
            <Each of={versions()} key={(version) => String(version.version)}>
              {(version) => (
                <View class="flex-row items-center gap-2 border-b border-border py-2">
                  <View class="flex-1">
                    <Text class="text-sm text-foreground">
                      v{version().version} · {version().name}
                    </Text>
                    <Text class="text-xs text-muted-foreground">
                      {version().created_at ?? "—"}
                    </Text>
                  </View>
                  <Button
                    testID={`agent-restore-${agentId() ?? ""}-${version().version}`}
                    disabled={busy()}
                    onPress={() => {
                      void restoreVersion(agentId() ?? "", version().version);
                    }}
                    class="rounded-(--radius) border border-border px-2 py-1 active:bg-muted disabled:opacity-50"
                  >
                    <Text class="text-xs text-foreground">恢复</Text>
                  </Button>
                </View>
              )}
            </Each>
          </View>
        )}
      </If>

      <If when={shareAgentId()}>
        {(agentId) => (
          <View class="gap-2 rounded-(--radius) border border-border p-3">
            <View class="flex-row items-center gap-2">
              <Text class="flex-1 text-sm font-medium text-foreground">分享管理</Text>
              <Button
                testID="agent-share-create"
                disabled={sharingBusy()}
                onPress={() => {
                  void generateShare(agentId() ?? "");
                }}
                class="rounded-(--radius) bg-primary/10 px-2 py-1 active:bg-primary/20 disabled:opacity-50"
              >
                <Text class="text-xs text-primary">生成链接</Text>
              </Button>
            </View>
            <If when={createdSharePath()}>
              <View class="gap-1 rounded-(--radius) bg-muted p-2">
                <Text class="text-xs text-muted-foreground">新分享链接（仅显示一次）</Text>
                <Text testID="agent-share-link" class="text-xs text-foreground">
                  {createdSharePath()}
                </Text>
                <Text testID="agent-share-token" class="text-xs text-muted-foreground">
                  {createdShareToken()}
                </Text>
                <Button
                  testID="agent-share-copy"
                  onPress={() => {
                    void copyShare();
                  }}
                  class="self-start rounded-(--radius) border border-border px-2 py-1 active:bg-background"
                >
                  <Text class="text-xs text-foreground">复制链接</Text>
                </Button>
              </View>
            </If>
            <Each of={shares()} key={(share) => share.id}>
              {(share) => (
                <View class="flex-row items-center gap-2 border-b border-border py-2">
                  <View class="flex-1">
                    <Text class="text-xs text-foreground">
                      {share().revoked_at
                        ? "已撤销"
                        : share().expires_at
                          ? `有效期至 ${share().expires_at}`
                          : "长期有效"}
                    </Text>
                    <Text class="text-xs text-muted-foreground">{share().id}</Text>
                  </View>
                  <If when={!share().revoked_at}>
                    <Button
                      testID={`agent-share-revoke-${share().id}`}
                      onPress={() => {
                        void revokeShare(share());
                      }}
                      class="rounded-(--radius) px-2 py-1 active:bg-muted"
                    >
                      <Text class="text-xs text-destructive">撤销</Text>
                    </Button>
                  </If>
                </View>
              )}
            </Each>
          </View>
        )}
      </If>

      <Each of={agents()} key={(agent) => agent.id}>
        {(agent) => (
          <View
            testID={`agent-row-${agent().id}`}
            class="flex-row items-center justify-between rounded-(--radius) border border-border p-2"
          >
            <View class="flex-1">
              <Text class="text-sm text-foreground">{agent().name}</Text>
              <Text class="text-xs text-muted-foreground">
                {agent().model} · v{agent().version ?? 1}
              </Text>
              <If when={agent().description}>
                <Text
                  class="text-xs text-muted-foreground"
                  style={{ numberOfLines: 1 }}
                >
                  {agent().description}
                </Text>
              </If>
              <Text class="text-xs text-muted-foreground" style={{ numberOfLines: 1 }}>
                {agent().tools.length > 0 ? agent().tools.join(", ") : "无工具白名单"}
                {agent().knowledge_collection_ids?.length
                  ? ` · ${agent().knowledge_collection_ids.length} 个知识集合`
                  : ""}
                {agent().actions?.length
                  ? ` · ${agent().actions.length} 个 Actions`
                  : ""}
              </Text>
              <Each
                of={agent().actions.filter(
                  (action) => action.auth_type === "oauth",
                )}
                key={(action) => action.name}
              >
                {(action) => (
                  <View class="mt-1 flex-row items-center gap-2">
                    <Text
                      testID={`agent-action-oauth-status-${agent().id}-${action().name}`}
                      class="flex-1 text-xs text-muted-foreground"
                    >
                      OAuth · {action().name} ·{" "}
                      {action().oauth_connected ? "当前账号已连接" : "当前账号未连接"}
                    </Text>
                    <Button
                      testID={
                        action().oauth_connected
                          ? `agent-action-oauth-disconnect-${agent().id}-${action().name}`
                          : `agent-action-oauth-connect-${agent().id}-${action().name}`
                      }
                      disabled={busy()}
                      onPress={() => {
                        if (action().oauth_connected) {
                          void disconnectActionOAuth(agent(), action());
                        } else {
                          void connectActionOAuth(agent(), action());
                        }
                      }}
                      class="rounded-(--radius) border border-border px-2 py-1 active:bg-muted disabled:opacity-50"
                    >
                      <Text class="text-xs text-foreground">
                        {action().oauth_connected ? "断开当前账号" : "连接当前账号"}
                      </Text>
                    </Button>
                  </View>
                )}
              </Each>
            </View>
            <View class="flex-row items-center gap-1">
              <If when={storePublishingEnabled()}>
                <Button
                  testID={`agent-store-manage-${agent().id}`}
                  onPress={() => {
                    void openStoreEditor(agent());
                  }}
                  class="rounded-(--radius) px-2 py-1 active:bg-muted"
                >
                  <Text class="text-xs text-foreground">商店</Text>
                </Button>
              </If>
              <Button
                testID={`agent-share-${agent().id}`}
                onPress={() => {
                  void showShares(agent());
                }}
                class="rounded-(--radius) px-2 py-1 active:bg-muted"
              >
                <Text class="text-xs text-foreground">分享</Text>
              </Button>
              <Button
                testID={`agent-versions-${agent().id}`}
                onPress={() => {
                  void showVersions(agent());
                }}
                class="rounded-(--radius) px-2 py-1 active:bg-muted"
              >
                <Text class="text-xs text-foreground">版本</Text>
              </Button>
              <Button
                testID={`agent-edit-${agent().id}`}
                onPress={() => startEdit(agent())}
                class="rounded-(--radius) px-2 py-1 active:bg-muted"
              >
                <Text class="text-xs text-foreground">编辑</Text>
              </Button>
              <Button
                testID={`agent-delete-${agent().id}`}
                onPress={() => {
                  void remove(agent());
                }}
                class="rounded-(--radius) px-2 py-1 active:bg-muted"
              >
                <Text class="text-xs text-destructive">删除</Text>
              </Button>
            </View>
          </View>
        )}
      </Each>
    </Scroll>
  );
}
