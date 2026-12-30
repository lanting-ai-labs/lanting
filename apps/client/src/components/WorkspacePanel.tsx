import { List, Scroll, signal, Text, token, View } from "nsh";
import type { Accessor } from "nsh";
import { AlertDialog, Button, Checkbox, Input, Select } from "nsh/base";
import type { SelectItem } from "nsh/base";

import {
  acceptInvitation,
  createInvitation,
  createSpace,
  deleteMember,
  deleteSpace,
  getMe,
  listInvitations,
  listMembers,
  listModels,
  readActiveSpace,
  revokeInvitation,
  updateMember,
  updateSpaceDetails,
  writeActiveSpace,
} from "../api";
import type { Invitation, Me, Member, Membership, ModelInfo } from "../api";
import { describeError, modelKey } from "../format";
import type { StoredAccount } from "../vault";
import { modelDisplayTitle, modelGroupLabel } from "./ModelSelect";
import { TeamConfigPanel } from "./TeamConfigPanel";

const roleItems: SelectItem[] = [
  { value: "owner", title: "Owner" },
  { value: "admin", title: "Admin" },
  { value: "member", title: "Member" },
  { value: "viewer", title: "Viewer" },
];

const fieldStyle = {
  paddingHorizontal: 10,
  paddingVertical: 8,
  borderWidth: 1,
  borderColor: token("input"),
  borderRadius: 8,
};

export interface WorkspacePanelProps {
  onLogout?: () => void;
  accounts?: Accessor<StoredAccount[]>;
  activeAccountId?: Accessor<string | null>;
  onSwitchAccount?: (userId: string) => void;
  onAddAccount?: () => void;
}

export function WorkspacePanel(props: WorkspacePanelProps = {}) {
  const me = signal<Me | null>(null);
  const activeSpace = signal<string | null>(null);
  const spaceName = signal("");
  const spaceDescription = signal("");
  const members = signal<Member[]>([]);
  const invitations = signal<Invitation[]>([]);
  const models = signal<ModelInfo[]>([]);
  const email = signal("");
  const role = signal<Membership["role"]>("member");
  const inviteToken = signal("");
  const createdToken = signal<string | null>(null);
  const newSpaceName = signal("");
  const newSpaceDescription = signal("");
  const newSpaceParent = signal("");
  const newSpaceInherit = signal(true);
  const newSpaceDefaultModel = signal("");
  const newSpaceInstructions = signal("");
  const message = signal<string | null>(null);
  const busy = signal(false);

  const currentMembership = (): Membership | null =>
    me()?.memberships.find((item) => item.space_id === activeSpace()) ?? null;
  const parentName = (parentId?: string | null): string =>
    me()?.memberships.find((item) => item.space_id === parentId)?.space_name ??
    (parentId ? parentId : "无（根空间）");
  const parentItems = (): SelectItem[] => [
    { value: "", title: "无（根空间）" },
    ...(me()?.memberships ?? [])
      .filter((item) => item.space_id !== activeSpace())
      .map((item) => ({ value: item.space_id, title: item.space_name })),
  ];
  const modelItems = (): SelectItem[] => [
    { value: "", title: "跟随父空间 / 服务端默认" },
    ...models().map((model) => ({
      value: modelKey(model),
      title: modelDisplayTitle(model),
      group: modelGroupLabel(model),
    })),
  ];

  const load = async (): Promise<void> => {
    try {
      const current = await getMe();
      me.set(current);
      let selected = await readActiveSpace();
      if (!selected || !current.memberships.some((item) => item.space_id === selected)) {
        selected = current.memberships[0]?.space_id ?? null;
        await writeActiveSpace(selected);
      }
      activeSpace.set(selected);
      spaceName.set(
        current.memberships.find((item) => item.space_id === selected)?.space_name ?? "",
      );
      spaceDescription.set(
        current.memberships.find((item) => item.space_id === selected)?.space_description ??
          "",
      );
      if (selected) {
        const [memberList, invitationList, modelList] = await Promise.all([
          listMembers(),
          listInvitations(),
          listModels(),
        ]);
        members.set(memberList);
        invitations.set(invitationList);
        models.set(modelList);
      } else {
        members.set([]);
        invitations.set([]);
        models.set([]);
      }
    } catch (error) {
      message.set(describeError(error));
    }
  };

  const canManage = (): boolean => {
    const membership = currentMembership();
    return membership?.role === "owner" || membership?.role === "admin";
  };

  const invite = async (): Promise<void> => {
    const target = email().trim().toLowerCase();
    if (!target) return;
    message.set(null);
    busy.set(true);
    try {
      const created = await createInvitation(target, role());
      invitations.update((list) => [created.invitation, ...list]);
      createdToken.set(created.token);
      email.set("");
    } catch (error) {
      message.set(describeError(error));
    } finally {
      busy.set(false);
    }
  };

  const redeem = async (): Promise<void> => {
    const token = inviteToken().trim();
    if (!token) return;
    message.set(null);
    busy.set(true);
    try {
      const updated = await acceptInvitation(token);
      me.set(updated);
      inviteToken.set("");
      message.set("已加入空间");
      await load();
    } catch (error) {
      message.set(describeError(error));
    } finally {
      busy.set(false);
    }
  };

  const addSpace = async (): Promise<void> => {
    const name = newSpaceName().trim();
    if (!name) return;
    message.set(null);
    try {
      const parent = newSpaceParent().trim() || null;
      const created = await createSpace({
        name,
        description: newSpaceDescription().trim() || undefined,
        parent_space_id: parent,
        inherit_from_parent: parent ? newSpaceInherit() : true,
        default_model: newSpaceDefaultModel().trim() || null,
        workspace_instructions: newSpaceInstructions().trim() || undefined,
      });
      newSpaceName.set("");
      newSpaceDescription.set("");
      newSpaceParent.set("");
      newSpaceInherit.set(true);
      newSpaceDefaultModel.set("");
      newSpaceInstructions.set("");
      await writeActiveSpace(created.space_id);
      message.set("空间已创建并完成基础信息初始化");
      await load();
    } catch (error) {
      message.set(describeError(error));
    }
  };

  const renameCurrentSpace = async (): Promise<void> => {
    const id = activeSpace();
    const name = spaceName().trim();
    if (!id || !name) return;
    message.set(null);
    try {
      const previousDescription =
        currentMembership()?.space_description?.trim() ?? "";
      const nextDescription = spaceDescription().trim();
      const descriptionChanged = nextDescription !== previousDescription;
      await updateSpaceDetails(id, {
        name,
        ...(descriptionChanged ? { description: nextDescription } : {}),
      });
      me.update((current) =>
        current
          ? {
              ...current,
              memberships: current.memberships.map((item) =>
                item.space_id === id
                  ? {
                      ...item,
                      space_name: name,
                      space_description: nextDescription,
                    }
                  : item,
              ),
            }
          : current,
      );
      message.set(descriptionChanged ? "空间信息已保存" : "空间已重命名");
    } catch (error) {
      message.set(describeError(error));
    }
  };

  const removeCurrentSpace = async (): Promise<void> => {
    const id = activeSpace();
    if (!id) return;
    const result = await AlertDialog.show({
      closeOnBackdropPress: true,
      title: "删除当前空间？",
      description: "空间内的会话、知识库和成员关系都会被永久删除。",
      actions: [
        { id: "cancel", label: "取消", role: "cancel" },
        { id: "delete", label: "删除", role: "destructive" },
      ],
    });
    if (result.action !== "delete") return;
    try {
      await deleteSpace(id);
      const remaining = me()?.memberships.filter((item) => item.space_id !== id) ?? [];
      const next = remaining[0]?.space_id ?? null;
      await writeActiveSpace(next);
      message.set("空间已删除，请重新加载会话");
      await load();
    } catch (error) {
      message.set(describeError(error));
    }
  };

  const changeRole = async (member: Member, next: Membership["role"]): Promise<void> => {
    message.set(null);
    try {
      const updated = await updateMember(member.user_id, next);
      members.update((list) =>
        list.map((item) => (item.user_id === updated.user_id ? updated : item)),
      );
    } catch (error) {
      message.set(describeError(error));
    }
  };

  const remove = async (member: Member): Promise<void> => {
    const result = await AlertDialog.show({
      closeOnBackdropPress: true,
      title: "移除成员？",
      description: `${member.email} 将立即失去这个空间的访问权限。`,
      actions: [
        { id: "cancel", label: "取消", role: "cancel" },
        { id: "delete", label: "移除", role: "destructive" },
      ],
    });
    if (result.action !== "delete") return;
    try {
      await deleteMember(member.user_id);
      members.update((list) => list.filter((item) => item.user_id !== member.user_id));
    } catch (error) {
      message.set(describeError(error));
    }
  };

  const revoke = async (invitation: Invitation): Promise<void> => {
    try {
      await revokeInvitation(invitation.id);
      invitations.update((list) =>
        list.map((item) =>
          item.id === invitation.id
            ? { ...item, revoked_at: new Date().toISOString() }
            : item,
        ),
      );
    } catch (error) {
      message.set(describeError(error));
    }
  };

  void load();

  return (
    <Scroll style={{ flex: 1 }} contentStyle={{ padding: 20, gap: 16 }}>
      <If when={message()}>
        {(value) => (
          <Text testID="workspace-message" class="text-sm text-destructive">
            {value()}
          </Text>
        )}
      </If>

      <If when={Boolean(props.accounts)}>
        <View testID="account-list" class="gap-2 rounded-(--radius) border border-border p-3">
          <Text class="text-sm font-semibold text-foreground">已保存账号</Text>
          <If when={(props.accounts?.() ?? []).length === 0}>
            <Text class="text-xs text-muted-foreground">暂无保存的账号</Text>
          </If>
          <Each of={props.accounts?.() ?? []} key={(account) => account.user_id}>
            {(account) => (
              <View
                testID={`account-row-${account().user_id}`}
                class="flex-row items-center justify-between gap-2 rounded-(--radius) bg-muted/40 px-2 py-1.5"
              >
                <View class="flex-1 gap-0.5">
                  <Text class="text-sm text-foreground" style={{ numberOfLines: 1 }}>
                    {account().display_name || account().email}
                  </Text>
                  <Text class="text-[11px] text-muted-foreground" style={{ numberOfLines: 1 }}>
                    {account().email}
                  </Text>
                </View>
                <If
                  when={props.activeAccountId?.() === account().user_id}
                  else={
                    <Button
                      testID={`account-switch-${account().user_id}`}
                      onPress={() => props.onSwitchAccount?.(account().user_id)}
                      class="rounded-(--radius) border border-border px-2 py-1 active:bg-muted"
                    >
                      <Text class="text-xs text-foreground">切换</Text>
                    </Button>
                  }
                >
                  <Text class="text-xs text-primary">当前</Text>
                </If>
              </View>
            )}
          </Each>
          <Button
            testID="account-add"
            onPress={() => props.onAddAccount?.()}
            class="self-start rounded-(--radius) border border-border px-2 py-1 active:bg-muted"
          >
            <Text class="text-xs text-foreground">添加账号</Text>
          </Button>
        </View>
      </If>

      <View class="gap-2 rounded-(--radius) border border-border p-3">
        <Text class="text-sm font-semibold text-foreground">当前空间</Text>
        <If
          when={canManage()}
          else={
            <Text class="text-sm text-foreground">
              {currentMembership()?.space_name ?? "尚未加入任何空间"}
            </Text>
          }
        >
          <View class="flex-row items-center gap-2">
            <Input
              testID="current-space-name"
              value={spaceName()}
              onChange={({ value }) => spaceName.set(value)}
              placeholder="空间名称"
              style={{ ...fieldStyle, flex: 1 }}
            />
            <Button
              testID="rename-space"
              disabled={!activeSpace() || !spaceName().trim()}
              onPress={() => {
                void renameCurrentSpace();
              }}
              class="rounded-(--radius) border border-border px-3 py-2 active:bg-muted"
            >
              <Text class="text-sm text-foreground">重命名</Text>
            </Button>
          </View>
          <Input
            testID="current-space-description"
            value={spaceDescription()}
            onChange={({ value }) => spaceDescription.set(value)}
            placeholder="空间简介（可选）"
            style={fieldStyle}
          />
          <Text testID="current-space-parent" class="text-xs text-muted-foreground">
            父空间：{parentName(currentMembership()?.parent_space_id)}
            {" · "}
            {currentMembership()?.parent_space_id
              ? currentMembership()?.inherit_from_parent === false
                ? "不继承父空间配置"
                : "继承父空间模型/MCP/Skill/插件配置"
              : "根空间"}
          </Text>
          <If when={activeSpace()}>
            <Button
              testID="delete-space"
              onPress={() => {
                void removeCurrentSpace();
              }}
              class="self-start rounded-(--radius) border border-destructive/40 px-3 py-1.5 active:bg-destructive/10"
            >
              <Text class="text-sm text-destructive">删除空间</Text>
            </Button>
          </If>
        </If>
        <Text class="text-xs text-muted-foreground">{currentMembership()?.role ?? "—"}</Text>
        <If when={props.onLogout}>
          <Button
            testID="logout-button"
            onPress={() => props.onLogout?.()}
            class="self-start rounded-(--radius) border border-border px-3 py-1.5 active:bg-muted"
          >
            <Text class="text-sm text-destructive">退出登录</Text>
          </Button>
        </If>
      </View>

      <View class="gap-2 rounded-(--radius) border border-border p-3">
        <Text class="text-sm font-semibold text-foreground">接受邀请</Text>
        <Input
          testID="invite-token-input"
          value={inviteToken()}
          onChange={({ value }) => inviteToken.set(value)}
          placeholder="粘贴一次性邀请 token"
          style={fieldStyle}
        />
        <Button
          testID="invite-accept"
          disabled={busy()}
          onPress={() => {
            void redeem();
          }}
          class="rounded-(--radius) bg-primary px-3 py-2 active:bg-primary/90"
        >
          <Text class="text-sm text-primary-foreground">接受邀请</Text>
        </Button>
      </View>

      <View class="gap-2 rounded-(--radius) border border-border p-3">
        <Text class="text-sm font-semibold text-foreground">创建空间</Text>
        <Input
          testID="new-space-name"
          value={newSpaceName()}
          onChange={({ value }) => newSpaceName.set(value)}
          placeholder="空间名称"
          style={fieldStyle}
        />
        <Input
          testID="new-space-description"
          value={newSpaceDescription()}
          onChange={({ value }) => newSpaceDescription.set(value)}
          placeholder="空间简介（可选）"
          style={fieldStyle}
        />
        <View class="gap-1">
          <Text class="text-xs text-muted-foreground">父空间</Text>
          <Select
            items={parentItems()}
            value={newSpaceParent()}
            onChange={({ value }) => {
              if (typeof value === "string") newSpaceParent.set(value);
            }}
            accessibilityLabel="父空间"
            popupClass="rounded-xl border border-border bg-popover p-1.5 shadow-lg"
            backdropClass="bg-black/30"
            itemClass="rounded-lg px-2.5 py-2 text-sm text-popover-foreground"
            trigger={
              <View
                testID="new-space-parent"
                class="flex-row items-center justify-between gap-2 rounded-(--radius) border border-input bg-background px-3 py-2 active:bg-accent"
              >
                <Text class="text-sm text-foreground">
                  {parentItems().find((item) => item.value === newSpaceParent())
                    ?.title ?? "无（根空间）"}
                </Text>
                <Text class="text-xs text-muted-foreground">▾</Text>
              </View>
            }
          />
        </View>
        <Checkbox
          testID="new-space-inherit"
          checked={newSpaceInherit()}
          onChange={({ checked }) => newSpaceInherit.set(checked)}
          class="flex-row items-center gap-2 py-1"
          indicatorClass="h-4 w-4 items-center justify-center rounded border border-input checked:border-primary checked:bg-primary"
          indicator={<Text class="text-xs text-primary-foreground">✓</Text>}
        >
          <Text class="text-xs text-foreground">
            默认继承父空间的模型、MCP、Skill 与插件配置
          </Text>
        </Checkbox>
        <View class="gap-1">
          <Text class="text-xs text-muted-foreground">默认模型</Text>
          <Select
            items={modelItems()}
            value={newSpaceDefaultModel()}
            onChange={({ value }) => {
              if (typeof value === "string") newSpaceDefaultModel.set(value);
            }}
            accessibilityLabel="新空间默认模型"
            popupClass="rounded-xl border border-border bg-popover p-1.5 shadow-lg"
            backdropClass="bg-black/30"
            itemClass="rounded-lg px-2.5 py-2 text-sm text-popover-foreground"
            trigger={
              <View
                testID="new-space-default-model"
                class="flex-row items-center justify-between gap-2 rounded-(--radius) border border-input bg-background px-3 py-2 active:bg-accent"
              >
                <Text class="text-sm text-foreground">
                  {modelItems().find(
                    (item) => item.value === newSpaceDefaultModel(),
                  )?.title ?? "跟随父空间 / 服务端默认"}
                </Text>
                <Text class="text-xs text-muted-foreground">▾</Text>
              </View>
            }
          />
        </View>
        <Input
          testID="new-space-instructions"
          value={newSpaceInstructions()}
          onChange={({ value }) => newSpaceInstructions.set(value)}
          placeholder="工作区指令（可选）"
          style={fieldStyle}
        />
        <Button
          testID="create-space"
          onPress={() => {
            void addSpace();
          }}
          class="rounded-(--radius) border border-border px-3 py-2 active:bg-muted"
        >
          <Text class="text-sm text-foreground">创建并初始化</Text>
        </Button>
      </View>

      <If when={canManage()}>
        <View class="gap-2 rounded-(--radius) border border-border p-3">
          <Text class="text-sm font-semibold text-foreground">邀请成员</Text>
          <Input
            testID="invite-email"
            value={email()}
            onChange={({ value }) => email.set(value)}
            placeholder="member@example.com"
            style={fieldStyle}
          />
          <Select
            items={roleItems}
            value={role()}
            onChange={({ value }) => role.set(value as Membership["role"])}
            accessibilityLabel="邀请角色"
          />
          <Button
            testID="invite-create"
            disabled={busy()}
            onPress={() => {
              void invite();
            }}
            class="rounded-(--radius) bg-primary px-3 py-2 active:bg-primary/90"
          >
            <Text class="text-sm text-primary-foreground">生成邀请</Text>
          </Button>
          <If when={createdToken()}>
            {(token) => (
              <View class="gap-1 rounded-(--radius) bg-muted p-2">
                <Text class="text-xs text-muted-foreground">一次性 token，仅显示一次</Text>
                <Text testID="created-invite-token" class="text-xs text-foreground">
                  {token()}
                </Text>
              </View>
            )}
          </If>
        </View>
      </If>

      <View class="gap-2">
        <Text class="text-sm font-semibold text-foreground">成员</Text>
        <List
          each={members()}
          keyExtractor={(member) => member.user_id}
          estimatedItemSize={64}
          style={{ maxHeight: 320 }}
        >
          {(member) => (
            <View class="flex-row items-center gap-2 rounded-(--radius) border border-border p-2">
              <View class="flex-1">
                <Text class="text-sm text-foreground">{member().display_name || member().email}</Text>
                <Text class="text-xs text-muted-foreground">{member().email}</Text>
              </View>
              <If
                when={canManage()}
                else={<Text class="text-xs text-muted-foreground">{member().role}</Text>}
              >
                <Select
                  items={roleItems}
                  value={member().role}
                  onChange={({ value }) => {
                    void changeRole(member(), value as Membership["role"]);
                  }}
                  accessibilityLabel={`${member().email} 的角色`}
                />
                <Button
                  onPress={() => {
                    void remove(member());
                  }}
                  class="rounded-(--radius) px-2 py-1 active:bg-muted"
                >
                  <Text class="text-xs text-destructive">移除</Text>
                </Button>
              </If>
            </View>
          )}
        </List>
      </View>

      <If when={canManage()}>
        <View class="gap-2">
          <Text class="text-sm font-semibold text-foreground">邀请记录</Text>
          <List
            each={invitations()}
            keyExtractor={(invitation) => invitation.id}
            estimatedItemSize={64}
            style={{ maxHeight: 320 }}
          >
            {(invitation) => (
              <View class="flex-row items-center gap-2 rounded-(--radius) border border-border p-2">
                <View class="flex-1">
                  <Text class="text-sm text-foreground">{invitation().email}</Text>
                  <Text class="text-xs text-muted-foreground">
                    {invitation().role}
                    {" · "}
                    {invitation().accepted_at
                      ? "已接受"
                      : invitation().revoked_at
                        ? "已撤销"
                        : `待接受 · 到期 ${invitation().expires_at}`}
                  </Text>
                </View>
                <If when={!invitation().accepted_at && !invitation().revoked_at}>
                  <Button
                    onPress={() => {
                      void revoke(invitation());
                    }}
                    class="rounded-(--radius) px-2 py-1 active:bg-muted"
                  >
                    <Text class="text-xs text-destructive">撤销</Text>
                  </Button>
                </If>
              </View>
            )}
          </List>
        </View>
      </If>
      <View class="border-t border-border pt-3">
        <TeamConfigPanel embedded />
      </View>
    </Scroll>
  );
}
