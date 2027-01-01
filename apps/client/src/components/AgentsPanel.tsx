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
  getAgentStoreAnalytics,
  getAgentStoreListingForAgent,
  getAgentStorePolicy,
  getMe,
  importAgentActions,
  installAgentShare,
  installAgentStoreListing,
  installAgentTemplate,
  listAgentShares,
  listAgentStore,
  listAgentTemplates,
  listAgentVersions,
  listAgents,
  listCollections,
  listMcpServers,
  listSkills,
  publishAgentStoreListing,
  previewAgentStoreInstallationUpdate,
  saveAgentStoreUpdateCopy,
  restoreAgentVersion,
  revokeAgentShare,
  startAgentActionOAuth,
  unfavoriteAgentStoreListing,
  unpublishAgentStoreListing,
  updateAgent,
  updateAgentStoreInstallation,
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
  AgentUpdatePreview,
  AgentTemplate,
  AgentVersion,
  AgentVisibility,
  Collection,
  McpServer,
  Me,
  Skill,
} from "../api";
import { apiBaseUrl } from "../config";
import { describeError } from "../format";
import { ModelSelect } from "./ModelSelect";
import { UiIcon } from "./UiIcon";

const fieldStyle = {
  paddingHorizontal: 10,
  paddingVertical: 9,
  borderWidth: 1,
  borderColor: token("input"),
  borderRadius: 8,
};

type AgentsSection = "market" | "team" | "mine";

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

function visibilityOf(agent: Agent): AgentVisibility {
  return agent.visibility === "private" ? "private" : "team";
}

function roleOf(agent: Agent): string {
  return agent.role?.trim() || "通用助手";
}

function uniqueStrings(values: string[]): string[] {
  return values.filter(
    (value, index) => value.length > 0 && values.indexOf(value) === index,
  );
}

export function AgentsPanel() {
  const agents = signal<Agent[]>([]);
  const me = signal<Me | null>(null);
  const templates = signal<AgentTemplate[]>([]);
  const collections = signal<Collection[]>([]);
  const mcpServers = signal<McpServer[]>([]);
  const availableSkills = signal<Skill[]>([]);
  const loading = signal(true);
  const pageError = signal<string | null>(null);
  const section = signal<AgentsSection>("team");
  const editorOpen = signal(false);
  const editingId = signal<string | null>(null);
  const advancedOpen = signal(false);
  const teamQuery = signal("");
  const mineQuery = signal("");

  const role = signal("");
  const name = signal("");
  const description = signal("");
  const model = signal("mock-model");
  const prompt = signal("");
  const tools = signal("");
  const skills = signal("");
  const selectedSkills = signal<string[]>([]);
  const selectedMcp = signal<string[]>([]);
  const budget = signal("");
  const starters = signal("");
  const selectedCollections = signal<string[]>([]);
  const visibility = signal<AgentVisibility>("private");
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

  const storeListings = signal<AgentStoreListing[]>([]);
  const storeBrowsingEnabled = signal(true);
  const storePublishingEnabled = signal(true);
  const storeQuery = signal("");
  const storeCategory = signal<AgentStoreCategory | "">("");
  const storeSort = signal<"popular" | "newest">("popular");
  const storeFavoritesOnly = signal(false);
  const storeMessage = signal<string | null>(null);
  const storeBusy = signal(false);
  const updatePreviewListingId = signal<string | null>(null);
  const updatePreviewChanges = signal<AgentUpdatePreview["changes"]>([]);
  const updatePreviewCurrentVersion = signal(0);
  const updatePreviewIncomingVersion = signal(0);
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
  const notice = signal<string | null>(null);
  const builderIdea = signal("");
  const builderMessage = signal<string | null>(null);
  const builderBusy = signal(false);
  const busy = signal(false);

  const optional = async <T,>(
    promise: Promise<T>,
    fallback: T,
  ): Promise<T> => {
    try {
      return await promise;
    } catch {
      return fallback;
    }
  };

  const load = async (): Promise<void> => {
    loading.set(true);
    pageError.set(null);
    try {
      const [agentList, templateList, collectionList, profile] =
        await Promise.all([
          listAgents(),
          optional(listAgentTemplates(), []),
          optional(listCollections(), []),
          optional(getMe(), null),
        ]);
      agents.set(agentList);
      templates.set(templateList);
      collections.set(collectionList);
      me.set(profile);

      const [policy, serverRows, skillRows] = await Promise.all([
        optional(getAgentStorePolicy(), {
          browsing_enabled: true,
          publishing_enabled: true,
        }),
        optional(listMcpServers(), []),
        optional(listSkills(), []),
      ]);
      storeBrowsingEnabled.set(policy.browsing_enabled);
      storePublishingEnabled.set(policy.publishing_enabled);
      mcpServers.set(serverRows);
      availableSkills.set(skillRows);
      storeListings.set(
        policy.browsing_enabled ? await optional(listAgentStore(), []) : [],
      );
    } catch (error) {
      pageError.set(describeError(error));
    } finally {
      loading.set(false);
    }
  };

  const resetForm = (): void => {
    editorOpen.set(false);
    editingId.set(null);
    advancedOpen.set(false);
    role.set("");
    name.set("");
    description.set("");
    model.set("mock-model");
    prompt.set("");
    tools.set("");
    skills.set("");
    selectedSkills.set([]);
    selectedMcp.set([]);
    budget.set("");
    starters.set("");
    selectedCollections.set([]);
    visibility.set("private");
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
    message.set(null);
  };

  const startCreate = (): void => {
    resetForm();
    notice.set(null);
    editorOpen.set(true);
  };

  const resetStoreEditor = (): void => {
    storeEditorAgentId.set(null);
    storeEditorCategory.set("other");
    storeEditorTags.set("");
    storeEditorPublished.set(false);
    storeAnalytics.set(null);
    storeMessage.set(null);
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
      notice.set(`已从内部市场安装 ${listing.name}`);
      await loadStore();
    } catch (error) {
      storeMessage.set(describeError(error));
    } finally {
      storeBusy.set(false);
    }
  };

  const updateStoreListing = async (listing: AgentStoreListing): Promise<void> => {
    storeBusy.set(true);
    storeMessage.set(null);
    try {
      const updated = await updateAgentStoreInstallation(listing.id);
      agents.update((rows) =>
        rows.map((agent) => (agent.id === updated.id ? updated : agent)),
      );
      storeListings.update((rows) =>
        rows.map((row) =>
          row.id === listing.id
            ? {
                ...row,
                installed_version: row.version,
                update_available: false,
              }
            : row,
        ),
      );
      storeMessage.set(`已更新 ${listing.name}；已有会话保留原版本`);
      updatePreviewListingId.set(null);
      updatePreviewChanges.set([]);
    } catch (error) {
      storeMessage.set(describeError(error));
    } finally {
      storeBusy.set(false);
    }
  };

  const previewStoreUpdate = async (listing: AgentStoreListing): Promise<void> => {
    storeBusy.set(true);
    storeMessage.set(null);
    try {
      const preview = await previewAgentStoreInstallationUpdate(listing.id);
      updatePreviewChanges.set(preview.changes);
      updatePreviewCurrentVersion.set(preview.current_version);
      updatePreviewIncomingVersion.set(preview.incoming_version);
      updatePreviewListingId.set(listing.id);
    } catch (error) {
      storeMessage.set(describeError(error));
    } finally {
      storeBusy.set(false);
    }
  };

  const saveStoreUpdateAsCopy = async (
    listing: AgentStoreListing,
  ): Promise<void> => {
    storeBusy.set(true);
    try {
      const copy = await saveAgentStoreUpdateCopy(listing.id);
      agents.update((rows) => [copy, ...rows]);
      updatePreviewListingId.set(null);
      updatePreviewChanges.set([]);
      storeMessage.set(`已另存为 ${copy.name}`);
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
          .filter((item) => !storeFavoritesOnly() || item.favorited),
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
        listing?.published ? await getAgentStoreAnalytics(agent.id, 7) : null,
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
      const tags = uniqueStrings(
        storeEditorTags()
          .split(/[\s,]+/)
          .map((tag) => tag.trim()),
      );
      const listing = await publishAgentStoreListing(agentId, {
        category: storeEditorCategory(),
        tags,
      });
      storeEditorPublished.set(listing.published);
      storeAnalytics.set(await getAgentStoreAnalytics(agentId, 7));
      storeMessage.set(`已发布 ${listing.name} 到内部市场`);
      notice.set(`${listing.name} 已发布到内部市场`);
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
      storeMessage.set("已从内部市场下架");
      notice.set("已从内部市场下架");
      await loadStore();
    } catch (error) {
      storeMessage.set(describeError(error));
    } finally {
      storeBusy.set(false);
    }
  };

  const startEdit = (agent: Agent): void => {
    notice.set(null);
    message.set(null);
    editorOpen.set(true);
    editingId.set(agent.id);
    advancedOpen.set(false);
    role.set(agent.role ?? "");
    name.set(agent.name);
    description.set(agent.description ?? "");
    model.set(agent.model);
    prompt.set(agent.system_prompt ?? "");
    tools.set(agent.tools.join(", "));
    const configuredSkills = new Set(
      availableSkills().map((skill) => skill.name),
    );
    selectedSkills.set(
      agent.skills.filter((skill) => configuredSkills.has(skill)),
    );
    skills.set(
      agent.skills.filter((skill) => !configuredSkills.has(skill)).join(", "),
    );
    selectedMcp.set([...(agent.mcp_server_ids ?? [])]);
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
    visibility.set(visibilityOf(agent));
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
        oauth_token_exchange_method:
          action.oauth_token_exchange_method ?? undefined,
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
      notice.set(`已解析 ${parsed.length} 个 Action`);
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

  const toggleMcp = (id: string, checked: boolean): void => {
    selectedMcp.update((items) =>
      checked
        ? items.includes(id)
          ? items
          : [...items, id]
        : items.filter((item) => item !== id),
    );
  };

  const toggleSkill = (nameValue: string, checked: boolean): void => {
    selectedSkills.update((items) =>
      checked
        ? items.includes(nameValue)
          ? items
          : [...items, nameValue]
        : items.filter((item) => item !== nameValue),
    );
  };

  const save = async (): Promise<void> => {
    if (!name().trim() || !model().trim()) {
      message.set("请填写 Agent 名称并选择模型");
      return;
    }
    message.set(null);
    busy.set(true);
    try {
      let parsedBudget: unknown;
      if (budget().trim()) {
        parsedBudget = JSON.parse(budget());
      }
      const skillNames = uniqueStrings([
        ...selectedSkills(),
        ...skills()
          .split(/[\s,]+/)
          .map((item) => item.trim()),
      ]);
      const input = {
        role: role().trim(),
        name: name().trim(),
        description: description().trim(),
        model: model().trim(),
        system_prompt: prompt().trim(),
        tools: uniqueStrings(
          tools()
            .split(/[\s,]+/)
            .map((item) => item.trim()),
        ),
        skills: skillNames,
        mcp_server_ids: selectedMcp(),
        budget: parsedBudget,
        conversation_starters: starters()
          .split("\n")
          .map((item) => item.trim())
          .filter(Boolean),
        knowledge_collection_ids: selectedCollections(),
        visibility: visibility(),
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
                ? uniqueStrings(
                    actionOAuthScopes()
                      .split(/[\s,]+/)
                      .map((scope) => scope.trim()),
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
        notice.set(`已保存 ${updated.name}`);
      } else {
        const created = await createAgent(input);
        agents.update((items) => [created, ...items]);
        section.set("mine");
        notice.set(
          created.visibility === "team"
            ? `已创建并共享 ${created.name}`
            : `已创建 ${created.name}，目前仅自己可见`,
        );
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
    notice.set(null);
    busy.set(true);
    try {
      const start = await startAgentActionOAuth(agent.id, action.name);
      await openUrl(start.authorization_url);
      notice.set("请在浏览器完成当前账号授权，然后刷新 Agent 列表");
    } catch (error) {
      notice.set(describeError(error));
    } finally {
      busy.set(false);
    }
  };

  const disconnectActionOAuth = async (
    agent: Agent,
    action: AgentAction,
  ): Promise<void> => {
    notice.set(null);
    busy.set(true);
    try {
      const updated = await disconnectAgentActionOAuth(agent.id, action.name);
      agents.update((items) =>
        items.map((item) => (item.id === updated.id ? updated : item)),
      );
      notice.set(`已断开 ${action.name} 的当前账号 OAuth`);
    } catch (error) {
      notice.set(describeError(error));
    } finally {
      busy.set(false);
    }
  };

  const shareToTeam = async (agent: Agent): Promise<void> => {
    notice.set(null);
    busy.set(true);
    try {
      const updated = await updateAgent(agent.id, { visibility: "team" });
      agents.update((items) =>
        items.map((item) => (item.id === updated.id ? updated : item)),
      );
      notice.set(`${updated.name} 已共享到团队`);
    } catch (error) {
      notice.set(describeError(error));
    } finally {
      busy.set(false);
    }
  };

  const installTemplate = async (template: AgentTemplate): Promise<void> => {
    notice.set(null);
    busy.set(true);
    try {
      const installed = await installAgentTemplate(template.id);
      agents.update((items) => [...installed, ...items]);
      section.set("team");
      notice.set(`已安装模板 ${template.name}`);
    } catch (error) {
      notice.set(describeError(error));
    } finally {
      busy.set(false);
    }
  };

  const showVersions = async (agent: Agent): Promise<void> => {
    notice.set(null);
    try {
      versions.set(await listAgentVersions(agent.id));
      versionAgentId.set(agent.id);
    } catch (error) {
      notice.set(describeError(error));
    }
  };

  const restoreVersion = async (
    agentId: string,
    version: number,
  ): Promise<void> => {
    notice.set(null);
    busy.set(true);
    try {
      const restored = await restoreAgentVersion(agentId, version);
      agents.update((items) =>
        items.map((item) => (item.id === agentId ? restored : item)),
      );
      versions.set(await listAgentVersions(agentId));
      notice.set(`已恢复到 v${version}`);
    } catch (error) {
      notice.set(describeError(error));
    } finally {
      busy.set(false);
    }
  };

  const showShares = async (agent: Agent): Promise<void> => {
    notice.set(null);
    createdSharePath.set(null);
    createdShareToken.set(null);
    try {
      shares.set(await listAgentShares(agent.id));
      shareAgentId.set(agent.id);
    } catch (error) {
      notice.set(describeError(error));
    }
  };

  const generateShare = async (agentId: string): Promise<void> => {
    notice.set(null);
    sharingBusy.set(true);
    try {
      const created = await createAgentShare(agentId);
      createdSharePath.set(created.path);
      createdShareToken.set(created.token);
      shares.set(await listAgentShares(agentId));
    } catch (error) {
      notice.set(describeError(error));
    } finally {
      sharingBusy.set(false);
    }
  };

  const copyShare = async (): Promise<void> => {
    const path = createdSharePath();
    const value = path ? `${apiBaseUrl()}${path}` : createdShareToken();
    if (!value) return;
    const result = await Clipboard.writeText(value);
    notice.set(result === "failed" ? "复制失败" : "分享链接已复制");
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
      notice.set("已撤销分享链接");
    } catch (error) {
      notice.set(describeError(error));
    }
  };

  const installShared = async (): Promise<void> => {
    const tokenValue = installToken().trim();
    if (!tokenValue) return;
    notice.set(null);
    sharingBusy.set(true);
    try {
      const installed = await installAgentShare(tokenValue);
      agents.update((items) => [installed, ...items]);
      installToken.set("");
      section.set("team");
      notice.set(`已安装共享 Agent ${installed.name}`);
    } catch (error) {
      notice.set(describeError(error));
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
      notice.set(`已删除 ${agent.name}`);
    } catch (error) {
      notice.set(describeError(error));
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
      builderMessage.set("草稿已生成，可继续调整角色、能力与发布范围");
    } catch (error) {
      builderMessage.set(describeError(error));
    } finally {
      builderBusy.set(false);
    }
  };

  const teamAgents = (): Agent[] => {
    const query = teamQuery().trim().toLowerCase();
    return agents().filter((agent) => {
      if (!query) return true;
      return [
        agent.name,
        agent.role ?? "",
        agent.description,
        agent.model,
        ...agent.tools,
        ...agent.skills,
      ]
        .join(" ")
        .toLowerCase()
        .includes(query);
    });
  };

  const myAgents = (): Agent[] => {
    const query = mineQuery().trim().toLowerCase();
    const userId = me()?.user_id;
    return agents().filter((agent) => {
      const mine =
        !agent.created_by_user_id ||
        (userId !== undefined && agent.created_by_user_id === userId);
      if (!mine) return false;
      if (!query) return true;
      return [
        agent.name,
        agent.role ?? "",
        agent.description,
        agent.model,
        ...agent.tools,
        ...agent.skills,
      ]
        .join(" ")
        .toLowerCase()
        .includes(query);
    });
  };

  const teamCount = (): number => agents().length;
  const mineCount = (): number => myAgents().length;
  const mcpName = (id: string): string =>
    mcpServers().find((server) => server.id === id)?.name ?? "已移除的 MCP";
  const agentMcpLabel = (agent: Agent): string => {
    const ids = agent.mcp_server_ids ?? [];
    return ids.length === 0
      ? "继承团队 MCP"
      : ids.map(mcpName).join(" · ");
  };
  const agentName = (id: string | null): string =>
    agents().find((agent) => agent.id === id)?.name ?? "Agent";
  const agentMeta = (id: string | null): string => {
    const agent = agents().find((item) => item.id === id);
    return agent ? `${agent.model} · v${agent.version ?? 1}` : "";
  };
  const isTeamVisible = (agent: Agent): boolean =>
    visibilityOf(agent) === "team";
  void load();

  return (
    <Scroll style={{ flex: 1 }} contentStyle={{ padding: 20, gap: 18 }}>
      <If when={!editorOpen() && !storeEditorAgentId() && !shareAgentId() && !versionAgentId()}>
        <View class="gap-4">
          <View class="flex-row flex-wrap items-start justify-between gap-3">
            <View class="min-w-0 flex-1 gap-1">
              <View class="flex-row items-center gap-2">
                <View class="h-9 w-9 items-center justify-center rounded-[8px] bg-primary/10">
                  <UiIcon name="bot" size={19} color={token("primary")} />
                </View>
                <View class="gap-0.5">
                  <Text class="text-lg font-semibold text-foreground">
                    Agents
                  </Text>
                  <Text class="text-xs text-muted-foreground">
                    创建专业角色，组合 Prompt、MCP 与 Skill，并在团队和市场间分发
                  </Text>
                </View>
              </View>
            </View>
            <Button
              testID="agent-create-new"
              onPress={startCreate}
              class="flex-row items-center gap-1.5 rounded-(--radius) bg-primary px-3.5 py-2.5 active:bg-primary/90"
            >
              <UiIcon
                name="plus"
                size={15}
                color={token("primary-foreground")}
              />
              <Text class="text-sm font-medium text-primary-foreground">
                新增 Agent
              </Text>
            </Button>
          </View>

          <View class="flex-row flex-wrap items-center gap-1 self-start rounded-(--radius) bg-muted p-1">
            <Button
              testID="settings-agent-tab-market"
              onPress={() => section.set("market")}
              class={
                section() === "market"
                  ? "flex-row items-center gap-1.5 rounded-[6px] bg-card px-3 py-2 shadow-sm"
                  : "flex-row items-center gap-1.5 rounded-[6px] px-3 py-2 active:bg-background/70"
              }
            >
              <UiIcon
                name="shopping-bag"
                size={15}
                color={token(
                  section() === "market" ? "foreground" : "muted-foreground",
                )}
              />
              <Text
                class={
                  section() === "market"
                    ? "text-sm font-medium text-foreground"
                    : "text-sm text-muted-foreground"
                }
              >
                内部市场
              </Text>
              <If when={storeBrowsingEnabled()}>
                <Text class="rounded-full bg-muted px-1.5 py-0.5 text-[11px] text-muted-foreground">
                  {storeListings().length}
                </Text>
              </If>
            </Button>
            <Button
              testID="settings-agent-tab-team"
              onPress={() => section.set("team")}
              class={
                section() === "team"
                  ? "flex-row items-center gap-1.5 rounded-[6px] bg-card px-3 py-2 shadow-sm"
                  : "flex-row items-center gap-1.5 rounded-[6px] px-3 py-2 active:bg-background/70"
              }
            >
              <UiIcon
                name="users"
                size={15}
                color={token(
                  section() === "team" ? "foreground" : "muted-foreground",
                )}
              />
              <Text
                class={
                  section() === "team"
                    ? "text-sm font-medium text-foreground"
                    : "text-sm text-muted-foreground"
                }
              >
                智能体
              </Text>
              <Text class="rounded-full bg-muted px-1.5 py-0.5 text-[11px] text-muted-foreground">
                {teamCount()}
              </Text>
            </Button>
            <Button
              testID="settings-agent-tab-mine"
              onPress={() => section.set("mine")}
              class={
                section() === "mine"
                  ? "flex-row items-center gap-1.5 rounded-[6px] bg-card px-3 py-2 shadow-sm"
                  : "flex-row items-center gap-1.5 rounded-[6px] px-3 py-2 active:bg-background/70"
              }
            >
              <UiIcon
                name="user"
                size={15}
                color={token(
                  section() === "mine" ? "foreground" : "muted-foreground",
                )}
              />
              <Text
                class={
                  section() === "mine"
                    ? "text-sm font-medium text-foreground"
                    : "text-sm text-muted-foreground"
                }
              >
                我创建的
              </Text>
              <Text class="rounded-full bg-muted px-1.5 py-0.5 text-[11px] text-muted-foreground">
                {mineCount()}
              </Text>
            </Button>
          </View>

          <If when={notice()}>
            {(text) => (
              <View class="flex-row items-center gap-2 rounded-(--radius) border border-primary/25 bg-primary/5 px-3 py-2">
                <UiIcon name="sparkles" size={14} color={token("primary")} />
                <Text
                  testID="agent-notice"
                  class="flex-1 text-xs text-foreground"
                >
                  {text()}
                </Text>
              </View>
            )}
          </If>
          <If when={pageError()}>
            {(text) => (
              <View class="rounded-(--radius) border border-destructive/30 bg-destructive/10 px-3 py-2">
                <Text class="text-xs text-destructive">{text()}</Text>
              </View>
            )}
          </If>
        </View>
      </If>

      <If when={editorOpen()}>
        <View class="gap-5">
          <View class="flex-row flex-wrap items-center justify-between gap-3 border-b border-border pb-3">
            <View class="flex-row items-center gap-2">
              <Button
                testID="agent-editor-back"
                onPress={resetForm}
                class="rounded-(--radius) border border-border px-3 py-2 active:bg-muted"
              >
                <Text class="text-sm text-foreground">返回</Text>
              </Button>
              <View class="gap-0.5">
                <Text class="text-base font-semibold text-foreground">
                  {editingId() ? "编辑 Agent" : "新增 Agent"}
                </Text>
                <Text class="text-xs text-muted-foreground">
                  配置角色、提示词与可调用能力
                </Text>
              </View>
            </View>
            <View class="flex-row items-center gap-2">
              <If when={editingId()}>
                <Button
                  testID="agent-cancel-edit"
                  onPress={resetForm}
                  class="rounded-(--radius) border border-border px-3 py-2 active:bg-muted"
                >
                  <Text class="text-sm text-foreground">取消</Text>
                </Button>
              </If>
              <Button
                testID="agent-create"
                onPress={() => {
                  void save();
                }}
                disabled={busy() || !name().trim() || !model().trim()}
                class="flex-row items-center gap-1.5 rounded-(--radius) bg-primary px-3.5 py-2 active:bg-primary/90 disabled:opacity-50"
              >
                <UiIcon
                  name="square-pen"
                  size={14}
                  color={token("primary-foreground")}
                />
                <Text class="text-sm font-medium text-primary-foreground">
                  {editingId() ? "保存修改" : "创建 Agent"}
                </Text>
              </Button>
            </View>
          </View>

          <View class="gap-4 border-b border-border pb-5">
            <View class="flex-row items-center gap-2">
              <UiIcon name="user" size={16} color={token("primary")} />
              <View class="gap-0.5">
                <Text class="text-sm font-medium text-foreground">角色与身份</Text>
                <Text class="text-xs text-muted-foreground">
                  决定 Agent 在列表与对话中的身份和默认模型
                </Text>
              </View>
            </View>
            <View class="flex-row flex-wrap gap-3">
              <View class="min-w-52 flex-1 gap-1.5">
                <Text class="text-xs font-medium text-muted-foreground">
                  角色
                </Text>
                <Input
                  testID="agent-role-input"
                  value={role()}
                  onChange={({ value }) => role.set(value)}
                  placeholder="如：研究助手、代码审查员"
                  style={fieldStyle}
                />
              </View>
              <View class="min-w-52 flex-1 gap-1.5">
                <Text class="text-xs font-medium text-muted-foreground">
                  名称
                </Text>
                <Input
                  testID="agent-name-input"
                  value={name()}
                  onChange={({ value }) => name.set(value)}
                  placeholder="Agent 名称"
                  style={fieldStyle}
                />
              </View>
            </View>
            <View class="gap-1.5">
              <Text class="text-xs font-medium text-muted-foreground">
                简介
              </Text>
              <Input
                testID="agent-description-input"
                value={description()}
                onChange={({ value }) => description.set(value)}
                placeholder="用一句话说明它擅长什么"
                style={fieldStyle}
              />
            </View>
            <View class="flex-row flex-wrap items-start gap-3">
              <View class="min-w-52 flex-1 gap-1.5">
                <Text class="text-xs font-medium text-muted-foreground">
                  默认模型
                </Text>
                <ModelSelect
                  testID="agent-model-input"
                  value={model}
                  onChange={(value) => model.set(value)}
                  accessibilityLabel="Agent 模型"
                />
              </View>
              <View class="min-w-52 flex-1 gap-1.5">
                <Text class="text-xs font-medium text-muted-foreground">
                  可见范围
                </Text>
                <View class="flex-row items-center gap-1 rounded-(--radius) bg-muted p-1">
                  <Button
                    testID="agent-visibility-private"
                    onPress={() => visibility.set("private")}
                    class={
                      visibility() === "private"
                        ? "flex-1 items-center rounded-[6px] bg-card px-2.5 py-2 shadow-sm"
                        : "flex-1 items-center rounded-[6px] px-2.5 py-2 active:bg-background/70"
                    }
                  >
                    <Text class="text-xs font-medium text-foreground">
                      仅自己
                    </Text>
                  </Button>
                  <Button
                    testID="agent-visibility-team"
                    onPress={() => visibility.set("team")}
                    class={
                      visibility() === "team"
                        ? "flex-1 items-center rounded-[6px] bg-card px-2.5 py-2 shadow-sm"
                        : "flex-1 items-center rounded-[6px] px-2.5 py-2 active:bg-background/70"
                    }
                  >
                    <Text class="text-xs font-medium text-foreground">
                      团队共享
                    </Text>
                  </Button>
                </View>
              </View>
            </View>
            <Text class="text-xs text-muted-foreground">
              {visibility() === "team"
                ? "团队成员可以直接在对话中 @ 使用；发布到内部市场后，组织内其他空间可以安装。"
                : "仅你可见。可随时共享到团队，共享后再发布到内部市场。"}
            </Text>
            <If when={editingId()}>
              <Checkbox
                testID="agent-enabled"
                checked={enabled()}
                onChange={({ checked }) => enabled.set(checked)}
                class="flex-row items-center gap-2 py-1"
                indicatorClass="h-4 w-4 items-center justify-center rounded border border-input checked:border-primary checked:bg-primary"
                indicator={
                  <Text class="text-xs text-primary-foreground">✓</Text>
                }
              >
                <Text class="text-sm text-foreground">启用 Agent</Text>
              </Checkbox>
            </If>
          </View>

          <View class="gap-4 border-b border-border pb-5">
            <View class="flex-row items-center gap-2">
              <UiIcon name="brain" size={16} color={token("primary")} />
              <View class="gap-0.5">
                <Text class="text-sm font-medium text-foreground">
                  角色提示词
                </Text>
                <Text class="text-xs text-muted-foreground">
                  定义工作方式、输出规范与对话开场
                </Text>
              </View>
            </View>
            <View class="gap-2 rounded-(--radius) border border-border bg-muted/25 p-3">
              <View class="flex-row items-center gap-2">
                <UiIcon
                  name="sparkles"
                  size={14}
                  color={token("primary")}
                />
                <Text class="text-xs font-medium text-foreground">
                  用自然语言生成草稿
                </Text>
              </View>
              <View class="flex-row items-center gap-2">
                <Input
                  testID="agent-builder-idea"
                  value={builderIdea()}
                  onChange={({ value }) => builderIdea.set(value)}
                  placeholder="描述用途，例如：帮助研究员查找并总结论文"
                  style={{ ...fieldStyle, flex: 1 }}
                />
                <Button
                  testID="agent-builder-draft"
                  disabled={builderBusy() || !builderIdea().trim()}
                  onPress={() => {
                    void generateDraft();
                  }}
                  class="rounded-(--radius) border border-primary/30 bg-primary/10 px-3 py-2 active:bg-primary/15 disabled:opacity-50"
                >
                  <Text class="text-xs font-medium text-primary">
                    {builderBusy() ? "生成中…" : "生成草稿"}
                  </Text>
                </Button>
              </View>
              <If when={builderMessage()}>
                {(text) => (
                  <Text
                    testID="agent-builder-message"
                    class="text-xs text-muted-foreground"
                  >
                    {text()}
                  </Text>
                )}
              </If>
            </View>
            <View class="gap-1.5">
              <Text class="text-xs font-medium text-muted-foreground">
                System Prompt
              </Text>
              <Input
                testID="agent-prompt-input"
                value={prompt()}
                onChange={({ value }) => prompt.set(value)}
                placeholder="说明角色目标、工作步骤、输出格式和边界"
                multiline
                style={{ ...fieldStyle, minHeight: 170 }}
              />
            </View>
            <View class="gap-1.5">
              <Text class="text-xs font-medium text-muted-foreground">
                对话开场白
              </Text>
              <Input
                testID="agent-starters-input"
                value={starters()}
                onChange={({ value }) => starters.set(value)}
                placeholder="每行一条，最多 6 条"
                multiline
                style={{ ...fieldStyle, minHeight: 76 }}
              />
            </View>
          </View>

          <View class="gap-4 border-b border-border pb-5">
            <View class="flex-row items-center gap-2">
              <UiIcon name="plug" size={16} color={token("primary")} />
              <View class="gap-0.5">
                <Text class="text-sm font-medium text-foreground">
                  工具与能力
                </Text>
                <Text class="text-xs text-muted-foreground">
                  绑定当前空间可用的 MCP、Skill 与知识集合
                </Text>
              </View>
            </View>

            <View class="gap-2">
              <View class="flex-row items-center justify-between gap-2">
                <Text class="text-xs font-medium text-muted-foreground">
                  MCP Servers
                </Text>
                <Text class="text-[11px] text-muted-foreground">
                  {selectedMcp().length === 0
                    ? "未选择时继承团队全部 MCP"
                    : `已选择 ${selectedMcp().length} 个`}
                </Text>
              </View>
              <If when={mcpServers().length > 0}>
                <View class="flex-row flex-wrap gap-2">
                  <Each of={mcpServers()} key={(server) => server.id}>
                    {(server) => (
                      <View class="min-w-52 flex-1">
                        <Checkbox
                          testID={`agent-mcp-${server().id}`}
                          checked={selectedMcp().includes(server().id)}
                          onChange={({ checked }) =>
                            toggleMcp(server().id, checked)
                          }
                          class="flex-row items-center gap-2 rounded-(--radius) border border-border px-3 py-2.5"
                          indicatorClass="h-4 w-4 items-center justify-center rounded border border-input checked:border-primary checked:bg-primary"
                          indicator={
                            <Text class="text-xs text-primary-foreground">
                              ✓
                            </Text>
                          }
                        >
                          <View class="min-w-0 flex-1">
                            <Text
                              class="text-sm text-foreground"
                              style={{ numberOfLines: 1 }}
                            >
                              {server().name}
                            </Text>
                            <Text class="text-[11px] text-muted-foreground">
                              {server().transport.toUpperCase()}
                              {server().enabled ? "" : " · 已停用"}
                              {server().oauth_enabled ? " · OAuth" : ""}
                            </Text>
                          </View>
                        </Checkbox>
                      </View>
                    )}
                  </Each>
                </View>
              </If>
              <If when={mcpServers().length === 0}>
                <Text class="rounded-(--radius) border border-dashed border-border px-3 py-3 text-xs text-muted-foreground">
                  当前空间还没有 MCP Server，可在“设置 → MCP / Skill”中添加。
                </Text>
              </If>
            </View>

            <View class="gap-2">
              <Text class="text-xs font-medium text-muted-foreground">
                Skills
              </Text>
              <If when={availableSkills().length > 0}>
                <View class="flex-row flex-wrap gap-2">
                  <Each of={availableSkills()} key={(skill) => skill.id}>
                    {(skill) => (
                      <View class="min-w-52 flex-1">
                        <Checkbox
                          testID={`agent-skill-${skill().id}`}
                          checked={selectedSkills().includes(skill().name)}
                          onChange={({ checked }) =>
                            toggleSkill(skill().name, checked)
                          }
                          class="flex-row items-center gap-2 rounded-(--radius) border border-border px-3 py-2.5"
                          indicatorClass="h-4 w-4 items-center justify-center rounded border border-input checked:border-primary checked:bg-primary"
                          indicator={
                            <Text class="text-xs text-primary-foreground">
                              ✓
                            </Text>
                          }
                        >
                          <View class="min-w-0 flex-1">
                            <Text
                              class="text-sm text-foreground"
                              style={{ numberOfLines: 1 }}
                            >
                              {skill().name}
                            </Text>
                            <Text
                              class="text-[11px] text-muted-foreground"
                              style={{ numberOfLines: 1 }}
                            >
                              {skill().description || "已导入 Skill"}
                            </Text>
                          </View>
                        </Checkbox>
                      </View>
                    )}
                  </Each>
                </View>
              </If>
              <Input
                testID="agent-skills-input"
                value={skills()}
                onChange={({ value }) => skills.set(value)}
                placeholder="也可手动输入 Skill 名称，逗号分隔"
                autoCapitalize="none"
                autoCorrect={false}
                style={fieldStyle}
              />
            </View>

            <If when={collections().length > 0}>
              <View class="gap-2">
                <Text class="text-xs font-medium text-muted-foreground">
                  知识集合
                </Text>
                <View class="flex-row flex-wrap gap-2">
                  <Each of={collections()} key={(collection) => collection.id}>
                    {(collection) => (
                      <View class="min-w-52 flex-1">
                        <Checkbox
                          testID={`agent-collection-${collection().id}`}
                          checked={selectedCollections().includes(
                            collection().id,
                          )}
                          onChange={({ checked }) =>
                            toggleCollection(collection().id, checked)
                          }
                          class="flex-row items-center gap-2 rounded-(--radius) border border-border px-3 py-2.5"
                          indicatorClass="h-4 w-4 items-center justify-center rounded border border-input checked:border-primary checked:bg-primary"
                          indicator={
                            <Text class="text-xs text-primary-foreground">
                              ✓
                            </Text>
                          }
                        >
                          <Text
                            class="flex-1 text-sm text-foreground"
                            style={{ numberOfLines: 1 }}
                          >
                            {collection().name}
                          </Text>
                        </Checkbox>
                      </View>
                    )}
                  </Each>
                </View>
              </View>
            </If>

            <View class="gap-2">
              <Button
                testID="agent-advanced-toggle"
                onPress={() => advancedOpen.update((value) => !value)}
                class="flex-row items-center justify-between rounded-(--radius) border border-border px-3 py-2.5 active:bg-muted"
              >
                <View class="flex-row items-center gap-2">
                  <UiIcon
                    name="code"
                    size={15}
                    color={token("muted-foreground")}
                  />
                  <Text class="text-sm text-foreground">高级能力</Text>
                  <Text class="text-xs text-muted-foreground">
                    工具白名单、预算与 HTTP Actions
                  </Text>
                </View>
                <UiIcon
                  name="chevron-down"
                  size={14}
                  color={token("muted-foreground")}
                />
              </Button>
              <If when={advancedOpen()}>
                <View class="gap-3 rounded-(--radius) border border-border bg-muted/20 p-3">
                  <Input
                    testID="agent-tools-input"
                    value={tools()}
                    onChange={({ value }) => tools.set(value)}
                    placeholder="工具白名单（逗号分隔，留空继承全部工具）"
                    autoCapitalize="none"
                    autoCorrect={false}
                    style={fieldStyle}
                  />
                  <Input
                    testID="agent-budget-input"
                    value={budget()}
                    onChange={({ value }) => budget.set(value)}
                    placeholder='预算 JSON，如 {"max_steps":0}'
                    autoCapitalize="none"
                    autoCorrect={false}
                    style={fieldStyle}
                  />
                  <View class="gap-2 border-t border-border pt-3">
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
                      placeholder="粘贴 OpenAPI 3 JSON / YAML"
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
                      class="self-start rounded-(--radius) border border-border bg-background px-3 py-2 active:bg-muted disabled:opacity-50"
                    >
                      <Text class="text-xs text-foreground">解析 OpenAPI</Text>
                    </Button>
                    <View class="flex-row flex-wrap items-center gap-2">
                      <Button
                        testID="agent-action-auth-type"
                        onPress={cycleActionAuth}
                        class="rounded-(--radius) border border-border bg-background px-2.5 py-1.5 active:bg-muted"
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
                          style={{ ...fieldStyle, flex: 1, minWidth: 180 }}
                        />
                        <Button
                          testID="agent-action-auth-location"
                          onPress={() =>
                            actionAuthLocation.update((value) =>
                              value === "header" ? "query" : "header",
                            )
                          }
                          class="rounded-(--radius) border border-border bg-background px-2.5 py-1.5 active:bg-muted"
                        >
                          <Text class="text-xs text-foreground">
                            {actionAuthLocation() === "header"
                              ? "Header"
                              : "Query"}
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
                        onChange={({ value }) =>
                          actionOAuthAuthorizationUrl.set(value)
                        }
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
                        onChange={({ value }) =>
                          actionOAuthClientId.set(value)
                        }
                        placeholder="OAuth Client ID"
                        autoCapitalize="none"
                        autoCorrect={false}
                        style={fieldStyle}
                      />
                      <Input
                        testID="agent-action-oauth-client-secret"
                        value={actionOAuthClientSecret()}
                        onChange={({ value }) =>
                          actionOAuthClientSecret.set(value)
                        }
                        placeholder="Client Secret（编辑时留空表示保留）"
                        autoCapitalize="none"
                        autoCorrect={false}
                        style={fieldStyle}
                      />
                      <Input
                        testID="agent-action-oauth-scopes"
                        value={actionOAuthScopes()}
                        onChange={({ value }) => actionOAuthScopes.set(value)}
                        placeholder="Scopes（空格分隔）"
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
                        class="self-start rounded-(--radius) border border-border bg-background px-2.5 py-1.5 active:bg-muted"
                      >
                        <Text class="text-xs text-foreground">
                          Token 交换：
                          {actionOAuthTokenExchangeMethod() === "default"
                            ? "Default"
                            : "Basic Auth"}
                        </Text>
                      </Button>
                    </If>
                    <Each
                      of={actions()}
                      key={(action, index) => `${action.name}-${index}`}
                    >
                      {(action, index) => (
                        <View class="flex-row items-center gap-2 rounded-(--radius) border border-border bg-background p-2">
                          <View class="min-w-0 flex-1">
                            <Text class="text-xs font-medium text-foreground">
                              {action().method} · {action().name}
                            </Text>
                            <Text
                              class="text-[11px] text-muted-foreground"
                              style={{ numberOfLines: 1 }}
                            >
                              {action().url}
                            </Text>
                          </View>
                          <Button
                            testID={`agent-action-remove-${index()}`}
                            onPress={() =>
                              actions.update((items) =>
                                items.filter(
                                  (_, itemIndex) => itemIndex !== index(),
                                ),
                              )
                            }
                            class="rounded-(--radius) px-2 py-1 active:bg-muted"
                          >
                            <Text class="text-xs text-destructive">移除</Text>
                          </Button>
                        </View>
                      )}
                    </Each>
                  </View>
                </View>
              </If>
            </View>
          </View>

          <If when={message()}>
            {(text) => (
              <View class="rounded-(--radius) border border-destructive/30 bg-destructive/10 px-3 py-2">
                <Text testID="agent-error" class="text-xs text-destructive">
                  {text()}
                </Text>
              </View>
            )}
          </If>

          <View class="flex-row flex-wrap items-center justify-between gap-2">
            <Text class="text-xs text-muted-foreground">
              保存后会生成新版本，可随时恢复历史配置
            </Text>
            <View class="flex-row items-center gap-2">
              <Button
                testID="agent-editor-cancel-bottom"
                onPress={resetForm}
                class="rounded-(--radius) border border-border px-3 py-2 active:bg-muted"
              >
                <Text class="text-sm text-foreground">取消</Text>
              </Button>
              <Button
                testID="agent-create-bottom"
                onPress={() => {
                  void save();
                }}
                disabled={busy() || !name().trim() || !model().trim()}
                class="rounded-(--radius) bg-primary px-3.5 py-2 active:bg-primary/90 disabled:opacity-50"
              >
                <Text class="text-sm font-medium text-primary-foreground">
                  {editingId() ? "保存修改" : "创建 Agent"}
                </Text>
              </Button>
            </View>
          </View>
        </View>
      </If>

      <If when={!editorOpen() && storeEditorAgentId() && storePublishingEnabled()}>
        <View class="gap-5">
          <View class="flex-row flex-wrap items-center justify-between gap-3 border-b border-border pb-3">
            <View class="flex-row items-center gap-2">
              <Button
                testID="agent-store-editor-close"
                onPress={resetStoreEditor}
                class="rounded-(--radius) border border-border px-3 py-2 active:bg-muted"
              >
                <Text class="text-sm text-foreground">返回</Text>
              </Button>
              <View class="gap-0.5">
                <Text class="text-base font-semibold text-foreground">
                  发布到内部市场
                </Text>
                <Text class="text-xs text-muted-foreground">
                  {agentName(storeEditorAgentId())}
                </Text>
              </View>
            </View>
            <View
              class={
                storeEditorPublished()
                  ? "rounded-full border border-primary/30 bg-primary/10 px-2.5 py-1"
                  : "rounded-full border border-border bg-muted px-2.5 py-1"
              }
            >
              <Text
                class={
                  storeEditorPublished()
                    ? "text-xs text-primary"
                    : "text-xs text-muted-foreground"
                }
              >
                {storeEditorPublished() ? "已发布" : "未发布"}
              </Text>
            </View>
          </View>

          <View class="gap-3 rounded-(--radius) border border-border p-4">
            <View class="gap-1">
              <Text class="text-sm font-medium text-foreground">
                市场展示信息
              </Text>
              <Text class="text-xs text-muted-foreground">
                发布后其他空间可搜索、收藏并安装到自己的工作空间
              </Text>
            </View>
            <View class="flex-row flex-wrap items-center gap-2">
              <Button
                testID="agent-store-editor-category"
                onPress={cycleStoreEditorCategory}
                class="rounded-(--radius) border border-border px-3 py-2 active:bg-muted"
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
                style={{ ...fieldStyle, flex: 1, minWidth: 220 }}
              />
            </View>
            <View class="flex-row flex-wrap items-center gap-2">
              <Button
                testID="agent-store-publish"
                disabled={storeBusy()}
                onPress={() => {
                  void saveStoreListing();
                }}
                class="flex-row items-center gap-1.5 rounded-(--radius) bg-primary px-3.5 py-2 active:bg-primary/90 disabled:opacity-50"
              >
                <UiIcon
                  name="shopping-bag"
                  size={14}
                  color={token("primary-foreground")}
                />
                <Text class="text-sm font-medium text-primary-foreground">
                  {storeEditorPublished() ? "更新发布" : "发布到市场"}
                </Text>
              </Button>
              <If when={storeEditorPublished()}>
                <Button
                  testID="agent-store-unpublish"
                  disabled={storeBusy()}
                  onPress={() => {
                    void unpublishStoreListing();
                  }}
                  class="rounded-(--radius) border border-destructive/40 px-3 py-2 active:bg-destructive/10 disabled:opacity-50"
                >
                  <Text class="text-sm text-destructive">下架</Text>
                </Button>
              </If>
            </View>
            <If when={storeMessage()}>
              {(text) => (
                <Text
                  testID="agent-store-message"
                  class="text-xs text-muted-foreground"
                >
                  {text()}
                </Text>
              )}
            </If>
          </View>

          <If when={storeAnalytics()}>
            {(analytics) => (
              <View class="gap-3 rounded-(--radius) border border-border p-4">
                <View class="flex-row items-center gap-2">
                  <UiIcon
                    name="activity"
                    size={15}
                    color={token("primary")}
                  />
                  <Text class="text-sm font-medium text-foreground">
                    最近 7 日表现
                  </Text>
                </View>
                <Text
                  testID="agent-store-analytics-total"
                  class="text-xs text-muted-foreground"
                >
                  累计 {analytics().installs_total} 次安装 ·{" "}
                  {analytics().runs_total} 次运行
                </Text>
                <Each of={analytics().daily} key={(day) => day.day}>
                  {(day) => (
                    <View class="flex-row items-center gap-3">
                      <Text class="w-14 text-[11px] text-muted-foreground">
                        {day().day.slice(5)}
                      </Text>
                      <View class="h-1.5 flex-1 rounded-full bg-muted">
                        <View
                          class="h-1.5 rounded-full bg-primary"
                          style={{
                            width: `${Math.min(
                              100,
                              Math.max(4, day().runs * 12),
                            )}%`,
                          }}
                        />
                      </View>
                      <Text class="w-24 text-right text-[11px] text-muted-foreground">
                        安装 {day().installs} · 运行 {day().runs}
                      </Text>
                    </View>
                  )}
                </Each>
              </View>
            )}
          </If>
        </View>
      </If>

      <If when={!editorOpen() && shareAgentId()}>
        <View class="gap-4">
          <View class="flex-row items-center gap-2 border-b border-border pb-3">
            <Button
              testID="agent-share-close"
              onPress={() => shareAgentId.set(null)}
              class="rounded-(--radius) border border-border px-3 py-2 active:bg-muted"
            >
              <Text class="text-sm text-foreground">返回</Text>
            </Button>
            <View class="gap-0.5">
              <Text class="text-base font-semibold text-foreground">
                分享链接
              </Text>
              <Text class="text-xs text-muted-foreground">
                {agentName(shareAgentId())}
              </Text>
            </View>
          </View>
          <View class="gap-3 rounded-(--radius) border border-border p-4">
            <View class="flex-row flex-wrap items-center justify-between gap-2">
              <Text class="text-sm text-muted-foreground">
                生成后可发送给其他空间安装
              </Text>
              <Button
                testID="agent-share-create"
                disabled={sharingBusy()}
                onPress={() => {
                  void generateShare(shareAgentId() ?? "");
                }}
                class="rounded-(--radius) bg-primary px-3 py-2 active:bg-primary/90 disabled:opacity-50"
              >
                <Text class="text-sm text-primary-foreground">生成链接</Text>
              </Button>
            </View>
            <If when={createdSharePath()}>
              <View class="gap-2 rounded-(--radius) bg-muted p-3">
                <Text class="text-xs font-medium text-foreground">
                  新分享链接（仅显示一次）
                </Text>
                <Text
                  testID="agent-share-link"
                  class="text-xs text-muted-foreground"
                >
                  {createdSharePath()}
                </Text>
                <Text
                  testID="agent-share-token"
                  class="text-[11px] text-muted-foreground"
                >
                  {createdShareToken()}
                </Text>
                <Button
                  testID="agent-share-copy"
                  onPress={() => {
                    void copyShare();
                  }}
                  class="self-start rounded-(--radius) border border-border bg-background px-2.5 py-1.5 active:bg-muted"
                >
                  <Text class="text-xs text-foreground">复制链接</Text>
                </Button>
              </View>
            </If>
            <Each of={shares()} key={(share) => share.id}>
              {(share) => (
                <View class="flex-row items-center gap-2 border-t border-border py-3">
                  <View class="min-w-0 flex-1 gap-0.5">
                    <Text class="text-xs text-foreground">
                      {share().revoked_at
                        ? "已撤销"
                        : share().expires_at
                          ? `有效期至 ${share().expires_at}`
                          : "长期有效"}
                    </Text>
                    <Text
                      class="text-[11px] text-muted-foreground"
                      style={{ numberOfLines: 1 }}
                    >
                      {share().id}
                    </Text>
                  </View>
                  <If when={!share().revoked_at}>
                    <Button
                      testID={`agent-share-revoke-${share().id}`}
                      onPress={() => {
                        void revokeShare(share());
                      }}
                      class="rounded-(--radius) px-2.5 py-1.5 active:bg-muted"
                    >
                      <Text class="text-xs text-destructive">撤销</Text>
                    </Button>
                  </If>
                </View>
              )}
            </Each>
            <If when={shares().length === 0}>
              <Text class="text-xs text-muted-foreground">
                暂无分享链接
              </Text>
            </If>
          </View>
        </View>
      </If>

      <If when={!editorOpen() && versionAgentId()}>
        <View class="gap-4">
          <View class="flex-row items-center gap-2 border-b border-border pb-3">
            <Button
              testID="agent-versions-close"
              onPress={() => versionAgentId.set(null)}
              class="rounded-(--radius) border border-border px-3 py-2 active:bg-muted"
            >
              <Text class="text-sm text-foreground">返回</Text>
            </Button>
            <View class="gap-0.5">
              <Text class="text-base font-semibold text-foreground">
                版本历史
              </Text>
              <Text class="text-xs text-muted-foreground">
                {agentName(versionAgentId())}
              </Text>
              <Text class="text-xs text-muted-foreground">
                {agentMeta(versionAgentId())}
              </Text>
            </View>
          </View>
          <View class="gap-0">
            <Each
              of={versions()}
              key={(version) => String(version.version)}
            >
              {(version) => (
                <View class="flex-row items-center gap-3 border-b border-border py-3">
                  <View class="h-8 w-8 items-center justify-center rounded-[8px] bg-muted">
                    <Text class="text-xs font-medium text-foreground">
                      v{version().version}
                    </Text>
                  </View>
                  <View class="min-w-0 flex-1 gap-0.5">
                    <Text class="text-sm text-foreground">
                      {version().name}
                      {version().role ? ` · ${version().role}` : ""}
                    </Text>
                    <Text class="text-xs text-muted-foreground">
                      {version().created_at ?? "—"}
                    </Text>
                  </View>
                  <Button
                    testID={`agent-restore-${versionAgentId() ?? ""}-${version().version}`}
                    disabled={busy()}
                    onPress={() => {
                      void restoreVersion(
                        versionAgentId() ?? "",
                        version().version,
                      );
                    }}
                    class="rounded-(--radius) border border-border px-3 py-1.5 active:bg-muted disabled:opacity-50"
                  >
                    <Text class="text-xs text-foreground">恢复</Text>
                  </Button>
                </View>
              )}
            </Each>
          </View>
        </View>
      </If>

      <If
        when={
          !editorOpen() &&
          !storeEditorAgentId() &&
          !shareAgentId() &&
          !versionAgentId()
        }
      >
        <If when={section() === "market"}>
          <If when={storeBrowsingEnabled()}>
            <View class="gap-4">
              <View class="gap-3">
                <View class="flex-row flex-wrap items-center gap-2">
                  <View class="min-w-64 flex-1">
                    <Input
                      testID="agent-store-search"
                      value={storeQuery()}
                      onChange={({ value }) => storeQuery.set(value)}
                      placeholder="搜索名称、角色、作者或标签"
                      autoCapitalize="none"
                      autoCorrect={false}
                      style={fieldStyle}
                    />
                  </View>
                  <Button
                    testID="agent-store-search-button"
                    disabled={storeBusy()}
                    onPress={() => {
                      void loadStore();
                    }}
                    class="flex-row items-center gap-1.5 rounded-(--radius) bg-primary px-3.5 py-2.5 active:bg-primary/90 disabled:opacity-50"
                  >
                    <UiIcon
                      name="search"
                      size={14}
                      color={token("primary-foreground")}
                    />
                    <Text class="text-sm text-primary-foreground">搜索</Text>
                  </Button>
                </View>
                <View class="flex-row flex-wrap items-center gap-2">
                  <Button
                    testID="agent-store-category-filter"
                    onPress={cycleStoreCategory}
                    class="rounded-(--radius) border border-border px-2.5 py-1.5 active:bg-muted"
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
                    class="rounded-(--radius) border border-border px-2.5 py-1.5 active:bg-muted"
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
                        ? "flex-row items-center gap-1.5 rounded-(--radius) bg-primary/10 px-2.5 py-1.5 active:bg-primary/15"
                        : "flex-row items-center gap-1.5 rounded-(--radius) border border-border px-2.5 py-1.5 active:bg-muted"
                    }
                  >
                    <UiIcon
                      name="bookmark"
                      size={13}
                      color={token(
                        storeFavoritesOnly()
                          ? "primary"
                          : "muted-foreground",
                      )}
                    />
                    <Text class="text-xs text-foreground">
                      {storeFavoritesOnly() ? "仅看收藏" : "全部"}
                    </Text>
                  </Button>
                  <Button
                    testID="agent-store-refresh"
                    disabled={storeBusy()}
                    onPress={() => {
                      void loadStore();
                    }}
                    class="flex-row items-center gap-1.5 rounded-(--radius) border border-border px-2.5 py-1.5 active:bg-muted disabled:opacity-50"
                  >
                    <UiIcon
                      name="refresh-cw"
                      size={13}
                      color={token("muted-foreground")}
                    />
                    <Text class="text-xs text-foreground">刷新</Text>
                  </Button>
                </View>
                <If when={storeMessage()}>
                  {(text) => (
                    <Text
                      testID="agent-store-message"
                      class="text-xs text-muted-foreground"
                    >
                      {text()}
                    </Text>
                  )}
                </If>
              </View>

              <If when={!loading() && storeListings().length === 0}>
                <View class="items-center gap-2 rounded-(--radius) border border-dashed border-border px-4 py-10">
                  <UiIcon
                    name="shopping-bag"
                    size={24}
                    color={token("muted-foreground")}
                  />
                  <Text class="text-sm text-foreground">没有匹配的 Agent</Text>
                  <Text class="text-xs text-muted-foreground">
                    调整关键词或分类，或稍后刷新内部市场
                  </Text>
                </View>
              </If>

              <Each of={storeListings()} key={(listing) => listing.id}>
                {(listing) => (
                  <View class="gap-3 rounded-(--radius) border border-border bg-card p-4">
                    <View class="flex-row items-start gap-3">
                      <View class="h-10 w-10 items-center justify-center rounded-[8px] bg-primary/10">
                        <UiIcon
                          name="bot"
                          size={19}
                          color={token("primary")}
                        />
                      </View>
                      <View class="min-w-0 flex-1 gap-1">
                        <View class="flex-row flex-wrap items-center gap-2">
                          <Text class="text-sm font-semibold text-foreground">
                            {listing().name}
                          </Text>
                          <If when={listing().role}>
                            {(roleValue) => (
                              <Text class="rounded-full bg-muted px-2 py-0.5 text-[11px] text-muted-foreground">
                                {roleValue()}
                              </Text>
                            )}
                          </If>
                          <If when={listing().creator_domain_verified}>
                            <View class="flex-row items-center gap-1 rounded-full border border-primary/25 bg-primary/5 px-2 py-0.5">
                              <UiIcon
                                name="shield"
                                size={11}
                                color={token("primary")}
                              />
                              <Text class="text-[11px] text-primary">
                                已验证
                              </Text>
                            </View>
                          </If>
                        </View>
                        <Text class="text-xs text-muted-foreground">
                          {listing().creator_name} ·{" "}
                          {agentStoreCategoryLabel(listing().category)} · v
                          {listing().version} · 跨空间可用
                        </Text>
                      </View>
                      <Button
                        testID={`agent-store-favorite-${listing().id}`}
                        accessibilityLabel={
                          listing().favorited ? "取消收藏" : "收藏"
                        }
                        disabled={storeBusy()}
                        onPress={() => {
                          void toggleStoreFavorite(listing());
                        }}
                        class={
                          listing().favorited
                            ? "flex-row items-center gap-1 rounded-(--radius) bg-primary/10 px-2.5 py-1.5 active:bg-primary/15 disabled:opacity-50"
                            : "flex-row items-center gap-1 rounded-(--radius) border border-border px-2.5 py-1.5 active:bg-muted disabled:opacity-50"
                        }
                      >
                        <UiIcon
                          name="bookmark"
                          size={13}
                          color={token(
                            listing().favorited
                              ? "primary"
                              : "muted-foreground",
                          )}
                        />
                        <Text class="text-xs text-foreground">
                          {listing().favorited ? "已收藏" : "收藏"}
                        </Text>
                      </Button>
                    </View>

                    <Text
                      class="text-sm text-muted-foreground"
                      style={{ numberOfLines: 2 }}
                    >
                      {listing().description}
                    </Text>

                    <View class="flex-row flex-wrap items-center gap-1.5">
                      <Text class="rounded-full bg-muted px-2 py-0.5 text-[11px] text-muted-foreground">
                        {listing().model}
                      </Text>
                      <If when={listing().skills.length > 0}>
                        <Text class="rounded-full bg-muted px-2 py-0.5 text-[11px] text-muted-foreground">
                          {listing().skills.length} 个 Skill
                        </Text>
                      </If>
                      <If when={(listing().mcp_servers?.length ?? 0) > 0}>
                        <Text class="rounded-full bg-muted px-2 py-0.5 text-[11px] text-muted-foreground">
                          MCP：{(listing().mcp_servers ?? []).join("、")}
                        </Text>
                      </If>
                      <Each of={listing().tags.slice(0, 4)} key={(tag) => tag}>
                        {(tag) => (
                          <Text class="rounded-full border border-border px-2 py-0.5 text-[11px] text-muted-foreground">
                            #{tag()}
                          </Text>
                        )}
                      </Each>
                    </View>

                    <View class="flex-row flex-wrap items-center justify-between gap-2 border-t border-border pt-3">
                      <Text class="text-xs text-muted-foreground">
                        {listing().install_count} 次安装 · {listing().run_count}{" "}
                        次运行
                        {listing().creator_domain
                          ? ` · ${listing().creator_domain}`
                          : ""}
                      </Text>
                      <View class="flex-row flex-wrap items-center gap-2">
                        <Button
                          testID={`agent-store-copy-${listing().id}`}
                          onPress={() => {
                            void copyStoreLink(listing());
                          }}
                          class="rounded-(--radius) border border-border px-2.5 py-1.5 active:bg-muted"
                        >
                          <Text class="text-xs text-foreground">复制链接</Text>
                        </Button>
                        <Button
                          testID={`agent-store-open-${listing().id}`}
                          onPress={() => {
                            void openUrl(
                              agentStorePublicUrl(listing().id),
                            ).catch(() => {});
                          }}
                          class="rounded-(--radius) border border-border px-2.5 py-1.5 active:bg-muted"
                        >
                          <Text class="text-xs text-foreground">公开页</Text>
                        </Button>
                        <Button
                          testID={`agent-store-install-${listing().id}`}
                          disabled={
                            storeBusy() ||
                            (listing().installed && !listing().update_available)
                          }
                          onPress={() => {
                            if (listing().update_available) {
                              void previewStoreUpdate(listing());
                            } else {
                              void installStoreListing(listing());
                            }
                          }}
                          class="flex-row items-center gap-1.5 rounded-(--radius) bg-primary px-3 py-1.5 active:bg-primary/90 disabled:opacity-50"
                        >
                          <UiIcon
                            name={
                              listing().installed && !listing().update_available
                                ? "shield"
                                : "download"
                            }
                            size={13}
                            color={token("primary-foreground")}
                          />
                          <Text class="text-xs font-medium text-primary-foreground">
                            {listing().update_available
                              ? `更新到 v${listing().version}`
                              : listing().installed
                                ? `已安装 v${listing().installed_version ?? listing().version}`
                                : "安装到空间"}
                          </Text>
                        </Button>
                      </View>
                    </View>
                    <If when={updatePreviewListingId() === listing().id}>
                      {() => (
                        <View testID={`agent-update-preview-${listing().id}`} class="gap-2 rounded-(--radius) border border-primary/30 bg-primary/5 p-3">
                          <Text class="text-xs font-medium text-foreground">
                            v{updatePreviewCurrentVersion()} → v{updatePreviewIncomingVersion()} 的变更
                          </Text>
                          <Each of={updatePreviewChanges()} key={(change) => change.field}>
                            {(change) => (
                              <View class="gap-0.5 border-t border-border pt-1.5">
                                <Text class="text-xs text-foreground">
                                  {change().field}{change().locally_modified ? " · 本地已修改" : ""}
                                </Text>
                                <Text class="text-[11px] text-muted-foreground">
                                  {JSON.stringify(change().current)} → {JSON.stringify(change().incoming)}
                                </Text>
                              </View>
                            )}
                          </Each>
                          <View class="flex-row justify-end gap-2">
                            <Button
                              onPress={() => {
                                updatePreviewListingId.set(null);
                                updatePreviewChanges.set([]);
                              }}
                              class="rounded-(--radius) px-2.5 py-1.5"
                            >
                              <Text class="text-xs text-foreground">取消</Text>
                            </Button>
                            <Button
                              testID={`agent-update-copy-${listing().id}`}
                              onPress={() => {
                                void saveStoreUpdateAsCopy(listing());
                              }}
                              class="rounded-(--radius) border border-border px-2.5 py-1.5"
                            >
                              <Text class="text-xs text-foreground">
                                {updatePreviewChanges().some(
                                  (change) => change.locally_modified,
                                )
                                  ? "保留原版并另存副本"
                                  : "另存副本"}
                              </Text>
                            </Button>
                            <Button
                              testID={`agent-update-confirm-${listing().id}`}
                              onPress={() => {
                                void updateStoreListing(listing());
                              }}
                              class="rounded-(--radius) bg-primary px-2.5 py-1.5"
                            >
                              <Text class="text-xs text-primary-foreground">确认替换</Text>
                            </Button>
                          </View>
                        </View>
                      )}
                    </If>
                  </View>
                )}
              </Each>
            </View>
          </If>
          <If when={!storeBrowsingEnabled()}>
            <View
              testID="agent-store-disabled"
              class="items-center gap-2 rounded-(--radius) border border-dashed border-border px-4 py-10"
            >
              <UiIcon
                name="lock"
                size={22}
                color={token("muted-foreground")}
              />
              <Text class="text-sm text-foreground">内部市场未启用</Text>
              <Text class="text-xs text-muted-foreground">
                当前空间策略已关闭跨空间 Agent 浏览
              </Text>
            </View>
          </If>
        </If>

        <If when={section() === "team"}>
          <View class="gap-4">
            <View class="flex-row flex-wrap items-center gap-2">
              <View class="min-w-64 flex-1">
                <Input
                  testID="agent-team-search"
                  value={teamQuery()}
                  onChange={({ value }) => teamQuery.set(value)}
                  placeholder="搜索本机可用 Agent、角色或能力"
                  autoCapitalize="none"
                  autoCorrect={false}
                  style={fieldStyle}
                />
              </View>
              <Text class="text-xs text-muted-foreground">
                {teamAgents().length} 个智能体可用
              </Text>
            </View>

            <If when={!loading() && teamAgents().length === 0}>
              <View class="items-center gap-2 rounded-(--radius) border border-dashed border-border px-4 py-10">
                <UiIcon
                  name="users"
                  size={24}
                  color={token("muted-foreground")}
                />
                <Text class="text-sm text-foreground">还没有可用的 Agent</Text>
                <Text class="text-xs text-muted-foreground">
                  新增一个 Agent，或从内部市场安装
                </Text>
                <Button
                  testID="agent-empty-create"
                  onPress={startCreate}
                  class="mt-1 rounded-(--radius) bg-primary px-3 py-2 active:bg-primary/90"
                >
                  <Text class="text-sm text-primary-foreground">
                    新增 Agent
                  </Text>
                </Button>
              </View>
            </If>

            <Each of={teamAgents()} key={(agent) => agent.id}>
              {(agent) => (
                <View
                  testID={`agent-row-${agent().id}`}
                  class="gap-3 rounded-(--radius) border border-border bg-card p-4"
                >
                  <View class="flex-row items-start gap-3">
                    <View class="h-10 w-10 items-center justify-center rounded-[8px] bg-primary/10">
                      <UiIcon
                        name="bot"
                        size={19}
                        color={token("primary")}
                      />
                    </View>
                    <View class="min-w-0 flex-1 gap-1">
                      <View class="flex-row flex-wrap items-center gap-2">
                        <Text class="text-sm font-semibold text-foreground">
                          {agent().name}
                        </Text>
                        <Text class="rounded-full bg-primary/10 px-2 py-0.5 text-[11px] text-primary">
                          {roleOf(agent())}
                        </Text>
                        <Text class="rounded-full bg-muted px-2 py-0.5 text-[11px] text-muted-foreground">
                          团队共享
                        </Text>
                        <If when={!agent().enabled}>
                          <Text class="rounded-full bg-muted px-2 py-0.5 text-[11px] text-muted-foreground">
                            已停用
                          </Text>
                        </If>
                      </View>
                      <Text
                        class="text-xs text-muted-foreground"
                        style={{ numberOfLines: 1 }}
                      >
                        {agent().model} · v{agent().version ?? 1}
                      </Text>
                    </View>
                    <Button
                      testID={`agent-edit-${agent().id}`}
                      onPress={() => startEdit(agent())}
                      class="flex-row items-center gap-1.5 rounded-(--radius) border border-border px-3 py-1.5 active:bg-muted"
                    >
                      <UiIcon
                        name="pencil"
                        size={13}
                        color={token("foreground")}
                      />
                      <Text class="text-xs text-foreground">编辑</Text>
                    </Button>
                  </View>

                  <Text
                    class="text-sm text-muted-foreground"
                    style={{ numberOfLines: 2 }}
                  >
                    {agent().description || "暂未填写简介"}
                  </Text>

                  <View class="flex-row flex-wrap items-center gap-1.5">
                    <Text class="rounded-full bg-muted px-2 py-0.5 text-[11px] text-muted-foreground">
                      MCP：{agentMcpLabel(agent())}
                    </Text>
                    <Text class="rounded-full bg-muted px-2 py-0.5 text-[11px] text-muted-foreground">
                      {agent().skills.length > 0
                        ? `${agent().skills.length} 个 Skill`
                        : "继承全部 Skill"}
                    </Text>
                    <If when={agent().tools.length > 0}>
                      <Text class="rounded-full bg-muted px-2 py-0.5 text-[11px] text-muted-foreground">
                        {agent().tools.length} 个工具
                      </Text>
                    </If>
                    <If when={agent().knowledge_collection_ids.length > 0}>
                      <Text class="rounded-full bg-muted px-2 py-0.5 text-[11px] text-muted-foreground">
                        {agent().knowledge_collection_ids.length} 个知识集合
                      </Text>
                    </If>
                    <If when={agent().actions.length > 0}>
                      <Text class="rounded-full bg-muted px-2 py-0.5 text-[11px] text-muted-foreground">
                        {agent().actions.length} 个 Actions
                      </Text>
                    </If>
                  </View>

                  <Each
                    of={agent().actions.filter(
                      (action) => action.auth_type === "oauth",
                    )}
                    key={(action) => action.name}
                  >
                    {(action) => (
                      <View class="flex-row flex-wrap items-center gap-2 rounded-(--radius) bg-muted/40 px-3 py-2">
                        <Text
                          testID={`agent-action-oauth-status-${agent().id}-${action().name}`}
                          class="min-w-0 flex-1 text-xs text-muted-foreground"
                        >
                          OAuth · {action().name} ·{" "}
                          {action().oauth_connected
                            ? "当前账号已连接"
                            : "当前账号未连接"}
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
                          class="rounded-(--radius) border border-border bg-background px-2.5 py-1 active:bg-muted disabled:opacity-50"
                        >
                          <Text class="text-xs text-foreground">
                            {action().oauth_connected
                              ? "断开当前账号"
                              : "连接当前账号"}
                          </Text>
                        </Button>
                      </View>
                    )}
                  </Each>

                  <View class="flex-row flex-wrap items-center gap-1 border-t border-border pt-3">
                    <If when={storePublishingEnabled()}>
                      <Button
                        testID={`agent-store-manage-${agent().id}`}
                        onPress={() => {
                          void openStoreEditor(agent());
                        }}
                        class="flex-row items-center gap-1.5 rounded-(--radius) px-2.5 py-1.5 active:bg-muted"
                      >
                        <UiIcon
                          name="shopping-bag"
                          size={13}
                          color={token("muted-foreground")}
                        />
                        <Text class="text-xs text-foreground">发布市场</Text>
                      </Button>
                    </If>
                    <Button
                      testID={`agent-share-${agent().id}`}
                      onPress={() => {
                        void showShares(agent());
                      }}
                      class="flex-row items-center gap-1.5 rounded-(--radius) px-2.5 py-1.5 active:bg-muted"
                    >
                      <UiIcon
                        name="share"
                        size={13}
                        color={token("muted-foreground")}
                      />
                      <Text class="text-xs text-foreground">分享链接</Text>
                    </Button>
                    <Button
                      testID={`agent-versions-${agent().id}`}
                      onPress={() => {
                        void showVersions(agent());
                      }}
                      class="flex-row items-center gap-1.5 rounded-(--radius) px-2.5 py-1.5 active:bg-muted"
                    >
                      <UiIcon
                        name="clock"
                        size={13}
                        color={token("muted-foreground")}
                      />
                      <Text class="text-xs text-foreground">版本</Text>
                    </Button>
                    <View class="flex-1" />
                    <Button
                      testID={`agent-delete-${agent().id}`}
                      accessibilityLabel={`删除 ${agent().name}`}
                      onPress={() => {
                        void remove(agent());
                      }}
                      class="rounded-(--radius) px-2.5 py-1.5 active:bg-muted"
                    >
                      <UiIcon
                        name="trash"
                        size={14}
                        color={token("destructive")}
                      />
                    </Button>
                  </View>
                </View>
              )}
            </Each>
          </View>
        </If>

        <If when={section() === "mine"}>
          <View class="gap-4">
            <View class="flex-row flex-wrap items-center gap-2">
              <View class="min-w-64 flex-1">
                <Input
                  testID="agent-mine-search"
                  value={mineQuery()}
                  onChange={({ value }) => mineQuery.set(value)}
                  placeholder="搜索我的 Agent"
                  autoCapitalize="none"
                  autoCorrect={false}
                  style={fieldStyle}
                />
              </View>
              <Text class="text-xs text-muted-foreground">
                {myAgents().length} 个由你创建
              </Text>
            </View>

            <If when={!loading() && myAgents().length === 0}>
              <View class="items-center gap-2 rounded-(--radius) border border-dashed border-border px-4 py-8">
                <UiIcon
                  name="bot"
                  size={24}
                  color={token("muted-foreground")}
                />
                <Text class="text-sm text-foreground">还没有你创建的 Agent</Text>
                <Text class="text-xs text-muted-foreground">
                  从角色和 Prompt 开始，组合 MCP 与 Skill
                </Text>
                <Button
                  testID="agent-mine-create"
                  onPress={startCreate}
                  class="mt-1 rounded-(--radius) bg-primary px-3 py-2 active:bg-primary/90"
                >
                  <Text class="text-sm text-primary-foreground">
                    新增 Agent
                  </Text>
                </Button>
              </View>
            </If>

            <Each of={myAgents()} key={(agent) => agent.id}>
              {(agent) => (
                <View
                  testID={`agent-row-${agent().id}`}
                  class="gap-3 rounded-(--radius) border border-border bg-card p-4"
                >
                  <View class="flex-row items-start gap-3">
                    <View
                      class={
                        isTeamVisible(agent())
                          ? "h-10 w-10 items-center justify-center rounded-[8px] bg-primary/10"
                          : "h-10 w-10 items-center justify-center rounded-[8px] bg-muted"
                      }
                    >
                      <UiIcon
                        name={isTeamVisible(agent()) ? "users" : "lock"}
                        size={18}
                        color={token(
                          isTeamVisible(agent()) ? "primary" : "muted-foreground",
                        )}
                      />
                    </View>
                    <View class="min-w-0 flex-1 gap-1">
                      <View class="flex-row flex-wrap items-center gap-2">
                        <Text class="text-sm font-semibold text-foreground">
                          {agent().name}
                        </Text>
                        <Text class="rounded-full bg-primary/10 px-2 py-0.5 text-[11px] text-primary">
                          {roleOf(agent())}
                        </Text>
                        <Text
                          class={
                            isTeamVisible(agent())
                              ? "rounded-full border border-primary/25 bg-primary/5 px-2 py-0.5 text-[11px] text-primary"
                              : "rounded-full bg-muted px-2 py-0.5 text-[11px] text-muted-foreground"
                          }
                        >
                          {isTeamVisible(agent()) ? "团队可见" : "仅自己"}
                        </Text>
                      </View>
                      <Text class="text-xs text-muted-foreground">
                        {agent().model} · v{agent().version ?? 1}
                      </Text>
                    </View>
                    <Button
                      testID={`agent-edit-${agent().id}`}
                      onPress={() => startEdit(agent())}
                      class="flex-row items-center gap-1.5 rounded-(--radius) border border-border px-3 py-1.5 active:bg-muted"
                    >
                      <UiIcon
                        name="pencil"
                        size={13}
                        color={token("foreground")}
                      />
                      <Text class="text-xs text-foreground">继续编辑</Text>
                    </Button>
                  </View>

                  <Text
                    class="text-sm text-muted-foreground"
                    style={{ numberOfLines: 2 }}
                  >
                    {agent().description || "暂未填写简介"}
                  </Text>

                  <View class="flex-row flex-wrap items-center gap-1.5">
                    <Text class="rounded-full bg-muted px-2 py-0.5 text-[11px] text-muted-foreground">
                      MCP：{agentMcpLabel(agent())}
                    </Text>
                    <Text class="rounded-full bg-muted px-2 py-0.5 text-[11px] text-muted-foreground">
                      {agent().skills.length > 0
                        ? `${agent().skills.length} 个 Skill`
                        : "继承全部 Skill"}
                    </Text>
                    <Text class="rounded-full bg-muted px-2 py-0.5 text-[11px] text-muted-foreground">
                      {agent().actions.length} 个 Actions
                    </Text>
                  </View>

                  <View class="flex-row flex-wrap items-center gap-2 border-t border-border pt-3">
                    <If when={!isTeamVisible(agent())}>
                      <Button
                        testID={`agent-share-team-${agent().id}`}
                        disabled={busy()}
                        onPress={() => {
                          void shareToTeam(agent());
                        }}
                        class="flex-row items-center gap-1.5 rounded-(--radius) bg-primary px-3 py-1.5 active:bg-primary/90 disabled:opacity-50"
                      >
                        <UiIcon
                          name="users"
                          size={13}
                          color={token("primary-foreground")}
                        />
                        <Text class="text-xs font-medium text-primary-foreground">
                          共享到团队
                        </Text>
                      </Button>
                    </If>
                    <If
                      when={
                        isTeamVisible(agent()) && storePublishingEnabled()
                      }
                    >
                      <Button
                        testID={`agent-store-manage-${agent().id}`}
                        onPress={() => {
                          void openStoreEditor(agent());
                        }}
                        class="flex-row items-center gap-1.5 rounded-(--radius) border border-border px-3 py-1.5 active:bg-muted"
                      >
                        <UiIcon
                          name="shopping-bag"
                          size={13}
                          color={token("muted-foreground")}
                        />
                        <Text class="text-xs text-foreground">发布到市场</Text>
                      </Button>
                    </If>
                    <Button
                      testID={`agent-share-${agent().id}`}
                      onPress={() => {
                        void showShares(agent());
                      }}
                      class="rounded-(--radius) px-2.5 py-1.5 active:bg-muted"
                    >
                      <Text class="text-xs text-foreground">分享链接</Text>
                    </Button>
                    <Button
                      testID={`agent-versions-${agent().id}`}
                      onPress={() => {
                        void showVersions(agent());
                      }}
                      class="rounded-(--radius) px-2.5 py-1.5 active:bg-muted"
                    >
                      <Text class="text-xs text-foreground">版本</Text>
                    </Button>
                    <View class="flex-1" />
                    <Button
                      testID={`agent-delete-${agent().id}`}
                      accessibilityLabel={`删除 ${agent().name}`}
                      onPress={() => {
                        void remove(agent());
                      }}
                      class="rounded-(--radius) px-2.5 py-1.5 active:bg-muted"
                    >
                      <UiIcon
                        name="trash"
                        size={14}
                        color={token("destructive")}
                      />
                    </Button>
                  </View>
                </View>
              )}
            </Each>

            <If when={templates().length > 0}>
              <View class="gap-3 border-t border-border pt-4">
                <View class="flex-row items-center gap-2">
                  <UiIcon
                    name="sparkles"
                    size={15}
                    color={token("primary")}
                  />
                  <Text class="text-sm font-medium text-foreground">
                    团队模板
                  </Text>
                </View>
                <Each of={templates()} key={(template) => template.id}>
                  {(template) => (
                    <View class="flex-row items-center gap-3 rounded-(--radius) border border-border px-3 py-2.5">
                      <View class="min-w-0 flex-1">
                        <Text class="text-sm text-foreground">
                          {template().name}
                        </Text>
                        <Text
                          class="text-xs text-muted-foreground"
                          style={{ numberOfLines: 1 }}
                        >
                          {template().agents
                            .map((item) => `${item.role || item.name}`)
                            .join(" · ")}
                        </Text>
                      </View>
                      <Button
                        testID={`agent-template-${template().id}`}
                        disabled={busy()}
                        onPress={() => {
                          void installTemplate(template());
                        }}
                        class="rounded-(--radius) bg-primary/10 px-3 py-1.5 active:bg-primary/15 disabled:opacity-50"
                      >
                        <Text class="text-xs text-primary">安装</Text>
                      </Button>
                    </View>
                  )}
                </Each>
              </View>
            </If>

            <View class="gap-3 border-t border-border pt-4">
              <View class="flex-row items-center gap-2">
                <UiIcon
                  name="download"
                  size={15}
                  color={token("muted-foreground")}
                />
                <View class="gap-0.5">
                  <Text class="text-sm font-medium text-foreground">
                    通过分享链接安装
                  </Text>
                  <Text class="text-xs text-muted-foreground">
                    安装后的 Agent 会进入当前团队的 Agents
                  </Text>
                </View>
              </View>
              <View class="flex-row flex-wrap items-center gap-2">
                <Input
                  testID="agent-install-token"
                  value={installToken()}
                  onChange={({ value }) => installToken.set(value)}
                  placeholder="粘贴分享 token 或链接"
                  autoCapitalize="none"
                  autoCorrect={false}
                  style={{ ...fieldStyle, flex: 1, minWidth: 240 }}
                />
                <Button
                  testID="agent-install"
                  disabled={sharingBusy() || !installToken().trim()}
                  onPress={() => {
                    void installShared();
                  }}
                  class="rounded-(--radius) bg-primary px-3.5 py-2 active:bg-primary/90 disabled:opacity-50"
                >
                  <Text class="text-sm text-primary-foreground">安装</Text>
                </Button>
              </View>
            </View>
          </View>
        </If>
      </If>
    </Scroll>
  );
}
