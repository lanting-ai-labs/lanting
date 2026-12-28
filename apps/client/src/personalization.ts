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
