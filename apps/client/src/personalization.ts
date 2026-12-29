export const RESPONSE_STYLES = [
  "default",
  "friendly",
  "candid",
  "efficient",
  "cynical",
] as const;

export type ResponseStyle = (typeof RESPONSE_STYLES)[number];

export const TTS_VOICES = [
  "alloy",
  "ash",
  "ballad",
  "coral",
  "echo",
  "fable",
  "onyx",
  "nova",
  "sage",
  "shimmer",
  "verse",
] as const;

export type TtsVoice = (typeof TTS_VOICES)[number];

export const SPEECH_LANGUAGES = [
  "auto",
  "zh-CN",
  "zh-TW",
  "en-US",
  "ja-JP",
  "ko-KR",
  "es-ES",
  "fr-FR",
  "de-DE",
  "pt-BR",
  "it-IT",
  "hi-IN",
  "ar-SA",
] as const;

export type SpeechLanguage = (typeof SPEECH_LANGUAGES)[number];

export function parseResponseStyle(value: unknown): ResponseStyle {
  return typeof value === "string" &&
    RESPONSE_STYLES.includes(value as ResponseStyle)
    ? (value as ResponseStyle)
    : "default";
}

export function parseTtsVoice(value: unknown): TtsVoice {
  return typeof value === "string" && TTS_VOICES.includes(value as TtsVoice)
    ? (value as TtsVoice)
    : "alloy";
}

export function parseSpeechLanguage(value: unknown): SpeechLanguage {
  return typeof value === "string" &&
    SPEECH_LANGUAGES.includes(value as SpeechLanguage)
    ? (value as SpeechLanguage)
    : "auto";
}

/** Maps the stored preference to the optional BCP 47 tag accepted by NSH Speech. */
export function speechLocale(value: SpeechLanguage): string | null {
  return value === "auto" ? null : value;
}
