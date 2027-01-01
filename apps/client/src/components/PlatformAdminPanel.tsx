import { signal, Text, token, View } from "nsh";
import { Button, Input } from "nsh/base";

import {
  createPlatformSpace,
  getPlatformStatus,
  listPlatformMembers,
  listPlatformSpaces,
  removePlatformMember,
  setPlatformMemberRole,
} from "../api";
import type { PlatformMember, PlatformSpace } from "../api";
import { describeError } from "../format";

const fieldStyle = {
  paddingHorizontal: 10,
  paddingVertical: 9,
  borderWidth: 1,
  borderColor: token("input"),
  borderRadius: 8,
};

export function PlatformAdminPanel() {
  const visible = signal(false);
  const spaces = signal<PlatformSpace[]>([]);
  const tenantId = signal("");
  const name = signal("");
  const administrator = signal("");
  const open = signal(false);
  const busy = signal(false);
  const error = signal<string | null>(null);
  const selected = signal<PlatformSpace | null>(null);
  const members = signal<PlatformMember[]>([]);
  const addUser = signal("");
  const addRole = signal<PlatformMember["role"]>("member");

  const load = async (): Promise<void> => {
    try {
      const status = await getPlatformStatus();
      visible.set(status.is_platform_admin);
      if (status.is_platform_admin) spaces.set(await listPlatformSpaces());
    } catch {
      visible.set(false);
    }
  };
  void load();

  const openSpace = async (space: PlatformSpace): Promise<void> => {
    selected.set(space);
    error.set(null);
    try {
      members.set(await listPlatformMembers(space.tenant_id, space.space_id));
    } catch (err) {
      members.set([]);
      error.set(describeError(err));
    }
  };

  const addMember = async (): Promise<void> => {
    const space = selected();
    if (!space || !addUser().trim()) return;
    try {
      const member = await setPlatformMemberRole(
        space.tenant_id,
        space.space_id,
        addUser().trim(),
        addRole(),
      );
      members.update((rows) => [
        member,
        ...rows.filter((row) => row.user_id !== member.user_id),
      ]);
      addUser.set("");
    } catch (err) {
      error.set(describeError(err));
    }
  };

  const changeRole = async (member: PlatformMember): Promise<void> => {
    const space = selected();
    if (!space) return;
    const next =
      member.role === "admin"
        ? "member"
        : member.role === "member"
          ? "viewer"
          : "admin";
    try {
      const updated = await setPlatformMemberRole(
        space.tenant_id,
        space.space_id,
        member.user_id,
        next,
      );
      members.update((rows) =>
        rows.map((row) => (row.user_id === member.user_id ? updated : row)),
      );
    } catch (err) {
      error.set(describeError(err));
    }
  };

  const removeMember = async (member: PlatformMember): Promise<void> => {
    const space = selected();
    if (!space) return;
    try {
      await removePlatformMember(
        space.tenant_id,
        space.space_id,
        member.user_id,
      );
      members.update((rows) => rows.filter((row) => row.user_id !== member.user_id));
    } catch (err) {
      error.set(describeError(err));
    }
  };

  const create = async (): Promise<void> => {
    if (!tenantId().trim() || !name().trim() || !administrator().trim()) {
      error.set("请填写组织 ID、空间名称和首位管理员用户 ID");
      return;
    }
    busy.set(true);
    error.set(null);
    try {
      const created = await createPlatformSpace({
        tenant_id: tenantId().trim(),
        name: name().trim(),
        administrator_user_id: administrator().trim(),
      });
      spaces.update((rows) => [created, ...rows]);
      tenantId.set("");
      name.set("");
      administrator.set("");
      open.set(false);
    } catch (err) {
      error.set(describeError(err));
    } finally {
      busy.set(false);
    }
  };

  return (
    <If when={visible()}>
      <View testID="platform-admin-panel" class="gap-3 rounded-(--radius) border border-border p-3">
        <View class="flex-row items-center justify-between gap-2">
          <View class="min-w-0 flex-1 gap-0.5">
            <Text class="text-sm font-semibold text-foreground">平台管理</Text>
            <Text class="text-xs text-muted-foreground">
              管理部署内空间与首位空间管理员，不读取空间内容
            </Text>
          </View>
          <Button
            testID="platform-space-new"
            onPress={() => open.update((value) => !value)}
            class="rounded-(--radius) bg-primary px-3 py-2"
          >
            <Text class="text-sm text-primary-foreground">创建空间</Text>
          </Button>
        </View>
        <If when={open()}>
          <View class="gap-2 rounded-(--radius) bg-muted/50 p-3">
            <Input
              testID="platform-space-tenant"
              value={tenantId()}
              onChange={({ value }) => tenantId.set(value)}
              placeholder="组织 UUID"
              style={fieldStyle}
            />
            <Input
              testID="platform-space-name"
              value={name()}
              onChange={({ value }) => name.set(value)}
              placeholder="空间名称"
              style={fieldStyle}
            />
            <Input
              testID="platform-space-admin"
              value={administrator()}
              onChange={({ value }) => administrator.set(value)}
              placeholder="首位管理员用户 UUID"
              style={fieldStyle}
            />
            <Button
              testID="platform-space-save"
              disabled={busy()}
              onPress={() => {
                void create();
              }}
              class="items-center rounded-(--radius) bg-primary px-3 py-2"
            >
              <Text class="text-sm text-primary-foreground">创建并指定管理员</Text>
            </Button>
          </View>
        </If>
        <If when={error()}>
          {(text) => <Text class="text-xs text-destructive">{text()}</Text>}
        </If>
        <Each of={spaces()} key={(space) => space.space_id}>
          {(space) => (
            <View class="flex-row items-center justify-between gap-2 rounded-(--radius) border border-border px-3 py-2">
              <View class="min-w-0 flex-1">
                <Text class="text-sm text-foreground">{space().space_name}</Text>
                <Text class="text-xs text-muted-foreground">
                  {space().tenant_name} · {space().admin_count} 位管理员 · {space().member_count} 位成员
                </Text>
              </View>
              <Button
                testID={`platform-space-open-${space().space_id}`}
                onPress={() => {
                  void openSpace(space());
                }}
                class="rounded-(--radius) border border-border px-2 py-1 active:bg-muted"
              >
                <Text class="text-xs text-foreground">管理成员</Text>
              </Button>
            </View>
          )}
        </Each>
        <If when={selected()}>
          {(space) => (
            <View testID="platform-members" class="gap-2 rounded-(--radius) bg-muted/40 p-3">
              <Text class="text-sm font-semibold text-foreground">
                {space().space_name} · 成员与角色
              </Text>
              <View class="flex-row flex-wrap gap-2">
                <View class="min-w-56 flex-1">
                  <Input
                    testID="platform-member-user"
                    value={addUser()}
                    onChange={({ value }) => addUser.set(value)}
                    placeholder="已有用户 UUID"
                    style={fieldStyle}
                  />
                </View>
                <Button
                  testID="platform-member-role"
                  onPress={() =>
                    addRole.set(
                      addRole() === "member"
                        ? "viewer"
                        : addRole() === "viewer"
                          ? "admin"
                          : "member",
                    )
                  }
                  class="rounded-(--radius) border border-border px-3 py-2"
                >
                  <Text class="text-xs text-foreground">{addRole()}</Text>
                </Button>
                <Button
                  testID="platform-member-add"
                  onPress={() => {
                    void addMember();
                  }}
                  class="rounded-(--radius) bg-primary px-3 py-2"
                >
                  <Text class="text-sm text-primary-foreground">添加成员</Text>
                </Button>
              </View>
              <Each of={members()} key={(member) => member.user_id}>
                {(member) => (
                  <View class="flex-row flex-wrap items-center gap-2 rounded-(--radius) border border-border bg-background px-3 py-2">
                    <View class="min-w-0 flex-1">
                      <Text class="text-sm text-foreground">{member().display_name}</Text>
                      <Text class="text-xs text-muted-foreground">{member().email}</Text>
                    </View>
                    <Button
                      onPress={() => {
                        void changeRole(member());
                      }}
                      class="rounded-(--radius) border border-border px-2 py-1"
                    >
                      <Text class="text-xs text-foreground">{member().role}</Text>
                    </Button>
                    <Button
                      onPress={() => {
                        void removeMember(member());
                      }}
                      class="rounded-(--radius) px-2 py-1 active:bg-muted"
                    >
                      <Text class="text-xs text-destructive">移除</Text>
                    </Button>
                  </View>
                )}
              </Each>
            </View>
          )}
        </If>
      </View>
    </If>
  );
}
