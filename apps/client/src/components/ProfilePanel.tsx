import { Scroll, signal, Text, View } from "nsh";
import { Button, Checkbox, Editor, Input } from "nsh/base";

import { getMe, updateMe } from "../api";
import { describeError } from "../format";

const fieldStyle = {
  paddingHorizontal: 10,
  paddingVertical: 8,
  borderWidth: 1,
  borderColor: "#d0d7de",
  borderRadius: 8,
};

export interface ProfilePanelProps {
  onUpdated?: () => void;
}

export function ProfilePanel(props: ProfilePanelProps = {}) {
  const email = signal("");
  const displayName = signal("");
  const defaultModel = signal("");
  const customInstructions = signal("");
  const showArchived = signal(false);
  const referenceSavedMemories = signal(true);
  const referenceChatHistory = signal(true);
  const basePreferences = signal<Record<string, unknown>>({});
  const message = signal<string | null>(null);
  const saved = signal(false);
  const busy = signal(false);

  const load = async (): Promise<void> => {
    try {
      const current = await getMe();
      email.set(current.email);
      displayName.set(current.display_name);
      const preferences = current.preferences ?? {};
      basePreferences.set(preferences);
      defaultModel.set(
        typeof preferences.default_model === "string" ? preferences.default_model : "",
      );
      customInstructions.set(
        typeof preferences.custom_instructions === "string"
          ? preferences.custom_instructions
          : "",
      );
      showArchived.set(Boolean(preferences.show_archived));
      referenceSavedMemories.set(preferences.reference_saved_memories !== false);
      referenceChatHistory.set(preferences.reference_chat_history !== false);
    } catch (error) {
      message.set(describeError(error));
    }
  };

  const save = async (): Promise<void> => {
    const name = displayName().trim();
    if (!name) {
      message.set("请填写显示名称");
      return;
    }
    message.set(null);
    saved.set(false);
    busy.set(true);
    try {
      const preferences: Record<string, unknown> = { ...basePreferences() };
      const model = defaultModel().trim();
      if (model) {
        preferences.default_model = model;
      } else {
        delete preferences.default_model;
      }
      const instructions = customInstructions().trim();
      if (instructions) {
        preferences.custom_instructions = instructions;
      } else {
        delete preferences.custom_instructions;
      }
      preferences.show_archived = showArchived();
      preferences.reference_saved_memories = referenceSavedMemories();
      preferences.reference_chat_history = referenceChatHistory();
      const updated = await updateMe({
        display_name: name,
        preferences,
      });
      basePreferences.set(updated.preferences ?? preferences);
      displayName.set(updated.display_name);
      saved.set(true);
      props.onUpdated?.();
    } catch (error) {
      message.set(describeError(error));
    } finally {
      busy.set(false);
    }
  };

  void load();

  return (
    <Scroll style={{ flex: 1 }} contentStyle={{ padding: 12, gap: 12 }}>
      <View class="gap-2 rounded-(--radius) border border-border p-3">
        <Text class="text-sm font-medium text-foreground">个人资料</Text>
        <View class="gap-1">
          <Text class="text-xs text-muted-foreground">邮箱</Text>
          <Text testID="profile-email" class="text-sm text-foreground">
            {email()}
          </Text>
        </View>
        <Input
          testID="profile-display-name"
          value={displayName()}
          onChange={({ value }) => displayName.set(value)}
          placeholder="显示名称"
          style={fieldStyle}
        />
      </View>

      <View class="gap-2 rounded-(--radius) border border-border p-3">
        <Text class="text-sm font-medium text-foreground">偏好设置</Text>
        <Input
          testID="profile-default-model"
          value={defaultModel()}
          onChange={({ value }) => defaultModel.set(value)}
          placeholder="默认模型（如 openai:gpt-4o，留空不指定）"
          autoCapitalize="none"
          autoCorrect={false}
          style={fieldStyle}
        />
        <View class="gap-1">
          <Text class="text-xs text-muted-foreground">自定义指令</Text>
          <View
            class="rounded-(--radius) border border-input"
            style={{ height: 110 }}
          >
            <Editor
              testID="profile-custom-instructions"
              value={customInstructions()}
              onChange={({ value }) => customInstructions.set(value)}
              language="markdown"
              lineNumbers={false}
              softWrap
              placeholder="例如：回答保持简洁，优先给出可执行步骤"
              style={{ flex: 1 }}
            />
          </View>
        </View>
        <Checkbox
          testID="profile-show-archived"
          checked={showArchived()}
          onChange={({ checked }) => showArchived.set(checked)}
          class="flex-row items-center gap-2 py-1"
          indicatorClass="h-4 w-4 items-center justify-center rounded border border-input checked:border-primary checked:bg-primary"
          indicator={<Text class="text-xs text-primary-foreground">✓</Text>}
        >
          <Text class="text-sm text-foreground">启动时默认打开归档箱</Text>
        </Checkbox>
        <Checkbox
          testID="profile-reference-memories"
          checked={referenceSavedMemories()}
          onChange={({ checked }) => referenceSavedMemories.set(checked)}
          class="flex-row items-center gap-2 py-1"
          indicatorClass="h-4 w-4 items-center justify-center rounded border border-input checked:border-primary checked:bg-primary"
          indicator={<Text class="text-xs text-primary-foreground">✓</Text>}
        >
          <Text class="text-sm text-foreground">引用已保存的记忆</Text>
        </Checkbox>
        <Checkbox
          testID="profile-reference-chat-history"
          checked={referenceChatHistory()}
          onChange={({ checked }) => referenceChatHistory.set(checked)}
          class="flex-row items-center gap-2 py-1"
          indicatorClass="h-4 w-4 items-center justify-center rounded border border-input checked:border-primary checked:bg-primary"
          indicator={<Text class="text-xs text-primary-foreground">✓</Text>}
        >
          <Text class="text-sm text-foreground">引用历史对话</Text>
        </Checkbox>
        <Button
          testID="profile-save"
          disabled={busy() || !displayName().trim()}
          onPress={() => {
            void save();
          }}
          class="items-center rounded-(--radius) bg-primary px-3 py-2 active:bg-primary/90 disabled:opacity-50"
        >
          <Text class="text-sm text-primary-foreground">保存资料与偏好</Text>
        </Button>
        <If when={message()}>
          {(text) => (
            <Text testID="profile-error" class="text-xs text-destructive">
              {text()}
            </Text>
          )}
        </If>
        <If when={saved()}>
          <Text testID="profile-saved" class="text-xs text-primary">
            已保存
          </Text>
        </If>
      </View>
    </Scroll>
  );
}
