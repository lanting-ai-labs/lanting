import { Clipboard, Scroll, signal, Text, token, View } from "nsh";
import { AlertDialog, Button, Checkbox, Editor, Input, Select } from "nsh/base";
import type { SelectItem } from "nsh/base";

import {
  bulkSessions,
  deleteMyAccount,
  exportMyData,
  getBuilderProfile,
  getLockedChatPin,
  getMe,
  updateBuilderProfile,
  updateMe,
  verifyBuilderProfile,
} from "../api";
import type { BuilderProfile, LockedChatPinStatus } from "../api";
import { describeError } from "../format";
import {
  parseSpeechLanguage,
  parseResponseStyle,
  parseTtsVoice,
  RESPONSE_STYLES,
  SPEECH_LANGUAGES,
  TTS_VOICES,
} from "../personalization";
import type {
  ResponseStyle,
  SpeechLanguage,
  TtsVoice,
} from "../personalization";
import { PublicProfilePanel } from "./PublicProfilePanel";
import { LockedChatPanel } from "./LockedChatPanel";
import { ModelSelect } from "./ModelSelect";

const fieldStyle = {
  paddingHorizontal: 10,
  paddingVertical: 8,
  borderWidth: 1,
  borderColor: token("input"),
  borderRadius: 8,
};

const responseStyleLabels: Record<ResponseStyle, string> = {
  default: "默认",
  friendly: "友好",
  candid: "直接",
  efficient: "高效",
  cynical: "犀利",
};

const responseStyleItems: SelectItem[] = RESPONSE_STYLES.map((value) => ({
  value,
  title: responseStyleLabels[value],
}));

const ttsVoiceItems: SelectItem[] = TTS_VOICES.map((value) => ({
  value,
  title: value.charAt(0).toUpperCase() + value.slice(1),
}));

const speechLanguageLabels: Record<SpeechLanguage, string> = {
  auto: "自动（跟随系统）",
  "zh-CN": "简体中文",
  "zh-TW": "繁體中文",
  "en-US": "English (US)",
  "ja-JP": "日本語",
  "ko-KR": "한국어",
  "es-ES": "Español",
  "fr-FR": "Français",
  "de-DE": "Deutsch",
  "pt-BR": "Português (Brasil)",
  "it-IT": "Italiano",
  "hi-IN": "हिन्दी",
  "ar-SA": "العربية",
};

const speechLanguageItems: SelectItem[] = SPEECH_LANGUAGES.map((value) => ({
  value,
  title: speechLanguageLabels[value],
}));

const toolStepItems: SelectItem[] = [
  { value: "default", title: "默认（8 步）" },
  { value: "16", title: "16 步" },
  { value: "32", title: "32 步" },
  { value: "64", title: "64 步" },
  { value: "128", title: "128 步" },
  { value: "unlimited", title: "不限制" },
];

function toolStepLabel(value: string): string {
  if (value === "default") return "默认（8 步）";
  if (value === "unlimited") return "不限制";
  return `${value} 步`;
}

export interface ProfilePanelProps {
  onUpdated?: () => void;
  onAccountDeleted?: () => void;
  onLockedChatPinChanged?: () => void;
}

export function ProfilePanel(props: ProfilePanelProps = {}) {
  const email = signal("");
  const displayName = signal("");
  const defaultModel = signal("");
  const nickname = signal("");
  const occupation = signal("");
  const aboutUser = signal("");
  const customInstructions = signal("");
  const responseStyle = signal<ResponseStyle>("default");
  const ttsVoice = signal<TtsVoice>("alloy");
  const speechLanguage = signal<SpeechLanguage>("auto");
  const toolMaxSteps = signal("default");
  const showArchived = signal(false);
  const saveMemories = signal(true);
  const referenceSavedMemories = signal(true);
  const referenceChatHistory = signal(true);
  const basePreferences = signal<Record<string, unknown>>({});
  const message = signal<string | null>(null);
  const saved = signal(false);
  const busy = signal(false);
  const exporting = signal(false);
  const deleting = signal(false);
  const bulkBusy = signal(false);
  const bulkMessage = signal<string | null>(null);
  const exportData = signal<string | null>(null);
  const exportMessage = signal<string | null>(null);
  const builderName = signal("");
  const builderWebsite = signal("");
  const builderDomain = signal<string | null>(null);
  const builderVerified = signal(false);
  const builderRecord = signal<string | null>(null);
  const builderValue = signal<string | null>(null);
  const builderMessage = signal<string | null>(null);
  const builderSaved = signal(false);
  const builderBusy = signal(false);
  const builderVerifying = signal(false);
  const lockedChatPin = signal<LockedChatPinStatus | null>(null);

  const applyBuilderProfile = (profile: BuilderProfile): void => {
    builderName.set(profile.display_name);
    builderWebsite.set(profile.website_url ?? "");
    builderDomain.set(profile.domain ?? null);
    builderVerified.set(profile.domain_verified);
    builderRecord.set(profile.verification_record ?? null);
    builderValue.set(profile.verification_value ?? null);
  };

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
      nickname.set(typeof preferences.nickname === "string" ? preferences.nickname : "");
      occupation.set(
        typeof preferences.occupation === "string" ? preferences.occupation : "",
      );
      aboutUser.set(
        typeof preferences.about_user === "string" ? preferences.about_user : "",
      );
      customInstructions.set(
        typeof preferences.custom_instructions === "string"
          ? preferences.custom_instructions
          : "",
      );
      responseStyle.set(parseResponseStyle(preferences.response_style));
      ttsVoice.set(parseTtsVoice(preferences.tts_voice));
      speechLanguage.set(parseSpeechLanguage(preferences.speech_language));
      const configuredToolSteps = preferences.tool_max_steps;
      toolMaxSteps.set(
        configuredToolSteps === 0
          ? "unlimited"
          : typeof configuredToolSteps === "number" &&
              Number.isInteger(configuredToolSteps) &&
              configuredToolSteps > 0
            ? String(configuredToolSteps)
            : "default",
      );
      showArchived.set(Boolean(preferences.show_archived));
      saveMemories.set(preferences.save_memories !== false);
      referenceSavedMemories.set(preferences.reference_saved_memories !== false);
      referenceChatHistory.set(preferences.reference_chat_history !== false);
      try {
        applyBuilderProfile(await getBuilderProfile());
      } catch (error) {
        builderMessage.set(describeError(error));
      }
      try {
        lockedChatPin.set(await getLockedChatPin());
      } catch {
        lockedChatPin.set(null);
      }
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
      const preferredName = nickname().trim();
      if (preferredName) {
        preferences.nickname = preferredName;
      } else {
        delete preferences.nickname;
      }
      const role = occupation().trim();
      if (role) {
        preferences.occupation = role;
      } else {
        delete preferences.occupation;
      }
      const background = aboutUser().trim();
      if (background) {
        preferences.about_user = background;
      } else {
        delete preferences.about_user;
      }
      const instructions = customInstructions().trim();
      if (instructions) {
        preferences.custom_instructions = instructions;
      } else {
        delete preferences.custom_instructions;
      }
      if (responseStyle() === "default") {
        delete preferences.response_style;
      } else {
        preferences.response_style = responseStyle();
      }
      if (ttsVoice() === "alloy") {
        delete preferences.tts_voice;
      } else {
        preferences.tts_voice = ttsVoice();
      }
      if (speechLanguage() === "auto") {
        delete preferences.speech_language;
      } else {
        preferences.speech_language = speechLanguage();
      }
      if (toolMaxSteps() === "default") {
        delete preferences.tool_max_steps;
      } else if (toolMaxSteps() === "unlimited") {
        preferences.tool_max_steps = 0;
      } else {
        preferences.tool_max_steps = Number(toolMaxSteps());
      }
      preferences.show_archived = showArchived();
      preferences.save_memories = saveMemories();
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

  const exportDataAction = async (): Promise<void> => {
    exportMessage.set(null);
    exporting.set(true);
    try {
      const data = await exportMyData();
      exportData.set(JSON.stringify(data, null, 2));
      exportMessage.set("数据已导出，可复制保存");
    } catch (error) {
      exportMessage.set(describeError(error));
    } finally {
      exporting.set(false);
    }
  };

  const copyExport = async (): Promise<void> => {
    const data = exportData();
    if (!data) return;
    try {
      const result = await Clipboard.writeText(data);
      exportMessage.set(result === "failed" ? "复制失败" : "导出数据已复制");
    } catch (error) {
      exportMessage.set(describeError(error));
    }
  };

  const saveBuilder = async (): Promise<void> => {
    const name = builderName().trim();
    if (!name) {
      builderMessage.set("请填写发布者名称");
      return;
    }
    builderMessage.set(null);
    builderSaved.set(false);
    builderBusy.set(true);
    try {
      const profile = await updateBuilderProfile({
        display_name: name,
        website_url: builderWebsite().trim() || null,
      });
      applyBuilderProfile(profile);
      builderSaved.set(true);
    } catch (error) {
      builderMessage.set(describeError(error));
    } finally {
      builderBusy.set(false);
    }
  };

  const verifyBuilder = async (): Promise<void> => {
    builderMessage.set(null);
    builderSaved.set(false);
    builderVerifying.set(true);
    try {
      const profile = await verifyBuilderProfile();
      applyBuilderProfile(profile);
      builderMessage.set("域名已验证");
    } catch (error) {
      builderMessage.set(describeError(error));
    } finally {
      builderVerifying.set(false);
    }
  };

  const copyBuilderValue = async (): Promise<void> => {
    const value = builderValue();
    if (!value) return;
    try {
      const result = await Clipboard.writeText(value);
      builderMessage.set(result === "failed" ? "复制失败" : "验证值已复制");
    } catch (error) {
      builderMessage.set(describeError(error));
    }
  };

  const deleteAccount = async (): Promise<void> => {
    const result = await AlertDialog.show({
      closeOnBackdropPress: true,
      title: "删除账号？",
      description: "账号删除后无法恢复，个人会话、记忆、提示词与通知将被清理。",
      actions: [
        { id: "cancel", label: "取消", role: "cancel" },
        { id: "delete", label: "删除", role: "destructive" },
      ],
    });
    if (result.action !== "delete") return;
    deleting.set(true);
    message.set(null);
    try {
      await deleteMyAccount();
      props.onAccountDeleted?.();
    } catch (error) {
      message.set(describeError(error));
      deleting.set(false);
    }
  };

  const archiveAllSessions = async (): Promise<void> => {
    const result = await AlertDialog.show({
      closeOnBackdropPress: true,
      title: "归档全部会话？",
      description: "当前空间内由你创建的普通会话会移入归档箱，可随时取消归档。",
      actions: [
        { id: "cancel", label: "取消", role: "cancel" },
        { id: "archive", label: "归档" },
      ],
    });
    if (result.action !== "archive") return;
    bulkMessage.set(null);
    bulkBusy.set(true);
    try {
      const output = await bulkSessions("archive", { all: true });
      bulkMessage.set(`已归档 ${output.affected} 个会话`);
      props.onUpdated?.();
    } catch (error) {
      bulkMessage.set(describeError(error));
    } finally {
      bulkBusy.set(false);
    }
  };

  const unarchiveAllSessions = async (): Promise<void> => {
    bulkMessage.set(null);
    bulkBusy.set(true);
    try {
      const output = await bulkSessions("unarchive", { all: true });
      bulkMessage.set(`已恢复 ${output.affected} 个会话`);
      props.onUpdated?.();
    } catch (error) {
      bulkMessage.set(describeError(error));
    } finally {
      bulkBusy.set(false);
    }
  };

  const deleteAllSessions = async (): Promise<void> => {
    const result = await AlertDialog.show({
      closeOnBackdropPress: true,
      title: "永久删除全部会话？",
      description: "当前空间内由你创建的普通会话及其消息、运行记录会被永久删除，此操作不可撤销。",
      actions: [
        { id: "cancel", label: "取消", role: "cancel" },
        { id: "delete", label: "永久删除", role: "destructive" },
      ],
    });
    if (result.action !== "delete") return;
    bulkMessage.set(null);
    bulkBusy.set(true);
    try {
      const output = await bulkSessions("delete", {
        all: true,
        confirm: "DELETE_ALL",
      });
      bulkMessage.set(`已永久删除 ${output.affected} 个会话`);
      props.onUpdated?.();
    } catch (error) {
      bulkMessage.set(describeError(error));
    } finally {
      bulkBusy.set(false);
    }
  };

  void load();

  return (
    <Scroll style={{ flex: 1 }} contentStyle={{ padding: 20, gap: 16 }}>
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

      <PublicProfilePanel onUpdated={props.onUpdated} />
      <LockedChatPanel
        status={lockedChatPin}
        onStatusChange={(status) => lockedChatPin.set(status)}
        onUpdated={props.onUpdated}
        onChanged={props.onLockedChatPinChanged}
      />

      <View class="gap-2 rounded-(--radius) border border-border p-3">
        <Text class="text-sm font-medium text-foreground">偏好设置</Text>
        <View class="gap-1">
          <Text class="text-xs text-muted-foreground">默认模型</Text>
          <ModelSelect
            testID="profile-default-model"
            value={defaultModel}
            onChange={(value) => defaultModel.set(value)}
            allowEmpty
            emptyLabel="不指定默认模型"
            accessibilityLabel="默认模型"
          />
        </View>
        <View class="gap-1">
          <Text class="text-xs text-muted-foreground">工具调用步数上限</Text>
          <Select
            items={toolStepItems}
            value={toolMaxSteps()}
            onChange={({ value }) => {
              if (typeof value === "string") toolMaxSteps.set(value);
            }}
            accessibilityLabel="工具调用步数上限"
            popupClass="rounded-(--radius) border border-border bg-popover p-1 shadow-md"
            backdropClass="bg-black/30"
            itemClass="rounded-(--radius) px-2 py-1.5 text-sm text-popover-foreground focus:bg-accent selected:font-medium"
            trigger={
              <View
                testID="profile-tool-max-steps-trigger"
                class="flex-row items-center justify-between gap-2 rounded-(--radius) border border-input bg-background px-2 py-2 active:bg-accent"
              >
                <Text class="text-sm text-foreground">
                  {toolStepLabel(toolMaxSteps())}
                </Text>
                <Text class="text-xs text-muted-foreground">▾</Text>
              </View>
            }
          />
          <Text class="text-[11px] text-muted-foreground">
            单次回复中模型调用工具的最大步数；选择“不限制”可避免长任务提前中止。
          </Text>
        </View>
        <View class="gap-1">
          <Text class="text-xs text-muted-foreground">希望如何称呼你</Text>
          <Input
            testID="profile-nickname"
            value={nickname()}
            onChange={({ value }) => nickname.set(value)}
            placeholder="昵称或称呼"
            style={fieldStyle}
          />
        </View>
        <View class="gap-1">
          <Text class="text-xs text-muted-foreground">职业或角色</Text>
          <Input
            testID="profile-occupation"
            value={occupation()}
            onChange={({ value }) => occupation.set(value)}
            placeholder="例如：产品经理、研究员、学生"
            style={fieldStyle}
          />
        </View>
        <View class="gap-1">
          <Text class="text-xs text-muted-foreground">更多关于你</Text>
          <View
            class="rounded-(--radius) border border-input"
            style={{ height: 90 }}
          >
            <Editor
              testID="profile-about-user"
              value={aboutUser()}
              onChange={({ value }) => aboutUser.set(value)}
              language="markdown"
              lineNumbers={false}
              softWrap
              placeholder="补充背景、目标或偏好，帮助助手更好地回答"
              style={{ flex: 1 }}
            />
          </View>
        </View>
        <View class="gap-1">
          <Text class="text-xs text-muted-foreground">回复指令</Text>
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
        <View class="gap-1">
          <Text class="text-xs text-muted-foreground">回复风格</Text>
          <Select
            items={responseStyleItems}
            value={responseStyle()}
            onChange={({ value }) => responseStyle.set(parseResponseStyle(value))}
            accessibilityLabel="回复风格"
            popupClass="rounded-(--radius) border border-border bg-popover p-1 shadow-md"
            backdropClass="bg-black/30"
            itemClass="rounded-(--radius) px-2 py-1.5 text-sm text-popover-foreground focus:bg-accent selected:font-medium"
            trigger={
              <View
                testID="profile-response-style"
                class="flex-row items-center justify-between gap-2 rounded-(--radius) border border-input bg-background px-2 py-2 active:bg-accent"
              >
                <Text class="text-sm text-foreground">
                  {responseStyleLabels[responseStyle()]}
                </Text>
                <Text class="text-xs text-muted-foreground">▾</Text>
              </View>
            }
          />
        </View>
        <View class="gap-1">
          <Text class="text-xs text-muted-foreground">朗读声音</Text>
          <Select
            items={ttsVoiceItems}
            value={ttsVoice()}
            onChange={({ value }) => ttsVoice.set(parseTtsVoice(value))}
            accessibilityLabel="朗读声音"
            popupClass="rounded-(--radius) border border-border bg-popover p-1 shadow-md"
            backdropClass="bg-black/30"
            itemClass="rounded-(--radius) px-2 py-1.5 text-sm text-popover-foreground focus:bg-accent selected:font-medium"
            trigger={
              <View
                testID="profile-tts-voice"
                class="flex-row items-center justify-between gap-2 rounded-(--radius) border border-input bg-background px-2 py-2 active:bg-accent"
              >
                <Text class="text-sm text-foreground">
                  {ttsVoice().charAt(0).toUpperCase() + ttsVoice().slice(1)}
                </Text>
                <Text class="text-xs text-muted-foreground">▾</Text>
              </View>
            }
          />
        </View>
        <View class="gap-1">
          <Text class="text-xs text-muted-foreground">听写语言</Text>
          <Select
            items={speechLanguageItems}
            value={speechLanguage()}
            onChange={({ value }) =>
              speechLanguage.set(parseSpeechLanguage(value))
            }
            accessibilityLabel="听写语言"
            popupClass="rounded-(--radius) border border-border bg-popover p-1 shadow-md"
            backdropClass="bg-black/30"
            itemClass="rounded-(--radius) px-2 py-1.5 text-sm text-popover-foreground focus:bg-accent selected:font-medium"
            trigger={
              <View
                testID="profile-speech-language"
                class="flex-row items-center justify-between gap-2 rounded-(--radius) border border-input bg-background px-2 py-2 active:bg-accent"
              >
                <Text class="text-sm text-foreground">
                  {speechLanguageLabels[speechLanguage()]}
                </Text>
                <Text class="text-xs text-muted-foreground">▾</Text>
              </View>
            }
          />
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
          testID="profile-save-memories"
          checked={saveMemories()}
          onChange={({ checked }) => saveMemories.set(checked)}
          class="flex-row items-center gap-2 py-1"
          indicatorClass="h-4 w-4 items-center justify-center rounded border border-input checked:border-primary checked:bg-primary"
          indicator={<Text class="text-xs text-primary-foreground">✓</Text>}
        >
          <Text class="text-sm text-foreground">自动保存长期记忆</Text>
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

      <View class="gap-2 rounded-(--radius) border border-border p-3">
        <Text class="text-sm font-medium text-foreground">发布者资料</Text>
        <Input
          testID="builder-name"
          value={builderName()}
          onChange={({ value }) => {
            builderSaved.set(false);
            builderName.set(value);
          }}
          placeholder="公开名称"
          style={fieldStyle}
        />
        <Input
          testID="builder-website"
          value={builderWebsite()}
          onChange={({ value }) => {
            builderSaved.set(false);
            builderWebsite.set(value);
          }}
          placeholder="https://example.com"
          autoCapitalize="none"
          autoCorrect={false}
          style={fieldStyle}
        />
        <Button
          testID="builder-save"
          disabled={builderBusy() || !builderName().trim()}
          onPress={() => {
            void saveBuilder();
          }}
          class="items-center rounded-(--radius) border border-border px-3 py-2 active:bg-muted disabled:opacity-50"
        >
          <Text class="text-sm text-foreground">
            {builderBusy() ? "保存中…" : "保存发布者资料"}
          </Text>
        </Button>
        <If when={Boolean(builderDomain())}>
          <Text testID="builder-domain-status" class="text-xs text-muted-foreground">
            {builderDomain()} · {builderVerified() ? "已验证" : "待验证"}
          </Text>
        </If>
        <If
          when={
            !builderVerified() &&
            Boolean(builderRecord()) &&
            Boolean(builderValue())
          }
        >
          <View class="gap-1 rounded-(--radius) border border-border p-2">
            <Text testID="builder-verification-record" class="text-xs text-foreground">
              TXT {builderRecord()}
            </Text>
            <Text testID="builder-verification-value" class="text-xs text-foreground">
              {builderValue()}
            </Text>
            <Button
              testID="builder-copy-verification"
              onPress={() => {
                void copyBuilderValue();
              }}
              class="self-start rounded-(--radius) border border-border px-2 py-1 active:bg-muted"
            >
              <Text class="text-xs text-foreground">复制验证值</Text>
            </Button>
          </View>
        </If>
        <Button
          testID="builder-verify"
          disabled={
            builderVerifying() ||
            builderBusy() ||
            !builderDomain() ||
            builderVerified()
          }
          onPress={() => {
            void verifyBuilder();
          }}
          class="items-center rounded-(--radius) bg-primary px-3 py-2 active:bg-primary/90 disabled:opacity-50"
        >
          <Text class="text-sm text-primary-foreground">
            {builderVerified()
              ? "域名已验证"
              : builderVerifying()
                ? "验证中…"
                : "验证域名"}
          </Text>
        </Button>
        <If when={builderSaved()}>
          <Text testID="builder-saved" class="text-xs text-primary">
            发布者资料已保存
          </Text>
        </If>
        <If when={builderMessage()}>
          {(text) => (
            <Text testID="builder-message" class="text-xs text-muted-foreground">
              {text()}
            </Text>
          )}
        </If>
      </View>

      <View class="gap-2 rounded-(--radius) border border-border p-3">
        <Text class="text-sm font-medium text-foreground">数据控制</Text>
        <View class="flex-row flex-wrap items-center gap-2">
          <Button
            testID="profile-export-data"
            disabled={exporting()}
            onPress={() => {
              void exportDataAction();
            }}
            class="rounded-(--radius) border border-border px-3 py-1.5 active:bg-muted disabled:opacity-50"
          >
            <Text class="text-sm text-foreground">
              {exporting() ? "导出中…" : "导出我的数据"}
            </Text>
          </Button>
          <If when={Boolean(exportData())}>
            <Button
              testID="profile-copy-export"
              onPress={() => {
                void copyExport();
              }}
              class="rounded-(--radius) border border-border px-3 py-1.5 active:bg-muted"
            >
              <Text class="text-sm text-foreground">复制导出</Text>
            </Button>
          </If>
          <Button
            testID="profile-delete-account"
            disabled={deleting()}
            onPress={() => {
              void deleteAccount();
            }}
            class="rounded-(--radius) border border-destructive/40 px-3 py-1.5 active:bg-destructive/10 disabled:opacity-50"
          >
            <Text class="text-sm text-destructive">
              {deleting() ? "删除中…" : "删除账号"}
            </Text>
          </Button>
        </View>
        <View class="flex-row flex-wrap items-center gap-2">
          <Button
            testID="profile-archive-all"
            disabled={bulkBusy()}
            onPress={() => {
              void archiveAllSessions();
            }}
            class="rounded-(--radius) border border-border px-3 py-1.5 active:bg-muted disabled:opacity-50"
          >
            <Text class="text-sm text-foreground">归档全部会话</Text>
          </Button>
          <Button
            testID="profile-unarchive-all"
            disabled={bulkBusy()}
            onPress={() => {
              void unarchiveAllSessions();
            }}
            class="rounded-(--radius) border border-border px-3 py-1.5 active:bg-muted disabled:opacity-50"
          >
            <Text class="text-sm text-foreground">取消归档全部</Text>
          </Button>
          <Button
            testID="profile-delete-all-sessions"
            disabled={bulkBusy()}
            onPress={() => {
              void deleteAllSessions();
            }}
            class="rounded-(--radius) border border-destructive/40 px-3 py-1.5 active:bg-destructive/10 disabled:opacity-50"
          >
            <Text class="text-sm text-destructive">删除全部会话</Text>
          </Button>
        </View>
        <If when={bulkMessage()}>
          {(text) => (
            <Text testID="profile-bulk-message" class="text-xs text-muted-foreground">
              {text()}
            </Text>
          )}
        </If>
        <If when={exportMessage()}>
          {(text) => (
            <Text testID="profile-export-message" class="text-xs text-muted-foreground">
              {text()}
            </Text>
          )}
        </If>
        <If when={Boolean(exportData())}>
          <Scroll
            class="rounded-(--radius) border border-border bg-muted/30"
            style={{ maxHeight: 180 }}
            contentStyle={{ padding: 8 }}
          >
            <Text testID="profile-export-preview" class="text-xs text-foreground">
              {exportData()}
            </Text>
          </Scroll>
        </If>
      </View>
    </Scroll>
  );
}
