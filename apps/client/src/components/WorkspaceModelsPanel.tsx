import { signal, Text, token, View } from "nsh";
import { Button, Input } from "nsh/base";

import {
  getSpaceSettings,
  listCredentials,
  listModelConfigs,
  listModels,
  updateSpaceSettings,
} from "../api";
import type { Credential, ModelConfig, ModelInfo } from "../api";
import { describeError } from "../format";

const fieldStyle = {
  paddingHorizontal: 10,
  paddingVertical: 9,
  borderWidth: 1,
  borderColor: token("input"),
  borderRadius: 8,
};

const auxiliaryModels: Record<"embedding" | "speech" | "transcription", string[]> = {
  embedding: ["text-embedding-3-small", "text-embedding-ada-002"],
  speech: ["gpt-4o-mini-tts", "tts-1", "tts-1-hd"],
  transcription: ["whisper-1", "gpt-4o-transcribe", "gpt-4o-mini-transcribe"],
};

export interface WorkspaceModelsPanelProps {
  onChanged?: () => void;
}

export function WorkspaceModelsPanel(props: WorkspaceModelsPanelProps = {}) {
  const chat = signal("");
  const embedding = signal("");
  const speech = signal("");
  const transcription = signal("");
  const chatOptions = signal<ModelInfo[]>([]);
  const configs = signal<ModelConfig[]>([]);
  const credentials = signal<Credential[]>([]);
  const message = signal<string | null>(null);
  const error = signal<string | null>(null);
  const busy = signal(false);
  const open = signal(false);

  const load = async (): Promise<void> => {
    try {
      const [settings, models, configList, credentialList] = await Promise.all([
        getSpaceSettings(),
        listModels(),
        listModelConfigs(),
        listCredentials(),
      ]);
      chat.set(settings.default_model ?? "");
      embedding.set(settings.embedding_model ?? "");
      speech.set(settings.speech_model ?? "");
      transcription.set(settings.transcription_model ?? "");
      chatOptions.set(models);
      configs.set(configList.filter((item) => item.scope === "team"));
      credentials.set(credentialList);
    } catch (err) {
      error.set(describeError(err));
    }
  };
  const toggle = (): void => {
    const next = !open();
    open.set(next);
    if (next) void load();
  };

  const roleOptions = (
    role: "embedding" | "speech" | "transcription",
  ): string[] => {
    const configured = configs().flatMap((config) =>
      config.models
        .filter((model) => (model.roles ?? ["chat"]).includes(role))
        .map((model) => `config:${config.id}:${model.id}`),
    );
    const credentialModels = credentials()
      .filter((credential) =>
        ["openai", "openai-compat"].includes(credential.provider),
      )
      .flatMap((credential) =>
        auxiliaryModels[role]
          .filter(
            (model) =>
              role !== "embedding" || model !== "text-embedding-3-large",
          )
          .map((model) => `credential:${credential.id}:${model}`),
      );
    return [...new Set([...configured, ...credentialModels])];
  };

  const save = async (): Promise<void> => {
    busy.set(true);
    error.set(null);
    message.set(null);
    try {
      await updateSpaceSettings(undefined, {
        defaultModel: chat().trim() || null,
        embeddingModel: embedding().trim() || null,
        speechModel: speech().trim() || null,
        transcriptionModel: transcription().trim() || null,
      });
      message.set("工作区模型设置已保存");
      props.onChanged?.();
    } catch (err) {
      error.set(describeError(err));
    } finally {
      busy.set(false);
    }
  };

  const field = (
    label: string,
    value: () => string,
    set: (value: string) => void,
    options: () => string[],
    testId: string,
  ) => (
    <View class="gap-1.5">
      <Text class="text-xs font-medium text-foreground">{label}</Text>
      <Input
        testID={testId}
        value={value()}
        onChange={({ value: next }) => set(next)}
        placeholder="从下方选择，或填写精确模型引用"
        autoCapitalize="none"
        autoCorrect={false}
        style={fieldStyle}
      />
      <View class="flex-row flex-wrap gap-1.5">
        <Each of={options()} key={(option) => option}>
          {(option) => (
            <Button
              onPress={() => set(option())}
              class="rounded-full border border-border px-2 py-1 active:bg-muted"
            >
              <Text class="text-[10px] text-muted-foreground">
                {option().replace(/^(config|credential):[^:]+:/, "")}
              </Text>
            </Button>
          )}
        </Each>
      </View>
    </View>
  );

  return (
    <View class="gap-3 rounded-(--radius) border border-border p-3">
      <View class="flex-row items-center justify-between gap-2">
        <View class="gap-0.5">
          <Text class="text-sm font-semibold text-foreground">工作区功能模型</Text>
          <Text class="text-xs text-muted-foreground">
            聊天兜底、知识嵌入、语音合成与语音转写
          </Text>
        </View>
        <Button
          testID="workspace-models-toggle"
          onPress={toggle}
          class="rounded-(--radius) border border-border px-3 py-1.5 active:bg-muted"
        >
          <Text class="text-xs text-foreground">{open() ? "收起" : "配置"}</Text>
        </Button>
      </View>
      <If when={open()}>
      <View class="gap-3">
      {field(
        "默认聊天模型",
        chat,
        chat.set,
        () => chatOptions().flatMap((model) => (model.selector ? [model.selector] : [])),
        "workspace-default-model",
      )}
      {field(
        "嵌入模型（1536 维）",
        embedding,
        embedding.set,
        () => roleOptions("embedding"),
        "workspace-embedding-model",
      )}
      {field(
        "语音合成模型",
        speech,
        speech.set,
        () => roleOptions("speech"),
        "workspace-speech-model",
      )}
      {field(
        "语音转写模型",
        transcription,
        transcription.set,
        () => roleOptions("transcription"),
        "workspace-transcription-model",
      )}
      <If when={error()}>
        {(value) => <Text class="text-xs text-destructive">{value()}</Text>}
      </If>
      <If when={message()}>
        {(value) => <Text class="text-xs text-primary">{value()}</Text>}
      </If>
      <Button
        testID="workspace-models-save"
        disabled={busy()}
        onPress={() => {
          void save();
        }}
        class="items-center rounded-(--radius) bg-primary px-3 py-2 active:bg-primary/90 disabled:opacity-50"
      >
        <Text class="text-sm text-primary-foreground">保存工作区模型</Text>
      </Button>
      </View>
      </If>
    </View>
  );
}
