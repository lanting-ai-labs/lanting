/** Human-readable text for a speech recognizer error code. */
export function voiceErrorMessage(code: string | null | undefined): string {
  switch (code) {
    case "not-allowed":
      return "未授予麦克风或语音识别权限";
    case "no-speech":
      return "没有听到说话内容";
    case "audio-capture":
      return "麦克风不可用";
    case "network":
      return "语音识别需要网络连接";
    case "language-not-supported":
      return "当前语言不支持语音识别";
    case "unavailable":
      return "当前平台不支持语音识别";
    default:
      return "语音识别失败";
  }
}

const CJK_CHARACTER =
  /[\u3040-\u30ff\u3400-\u4dbf\u4e00-\u9fff\uac00-\ud7af]/;

/**
 * Appends a live dictation result to an existing composer draft.
 *
 * Latin text gets one separating space, while CJK-to-CJK and punctuation
 * boundaries stay compact. The existing draft is preserved verbatim otherwise.
 */
export function mergeDictation(base: string, transcript: string): string {
  const spoken = transcript.trim();
  if (!spoken) return base;
  if (!base.trim()) return spoken;
  const left = base.replace(/\s+$/, "");
  const right = spoken.replace(/^\s+/, "");
  if (!right) return left;
  const last = left.slice(-1);
  const first = right.slice(0, 1);
  if (/^[,.;:!?，。；：！？、）)\]】》」』]/u.test(first)) {
    return `${left}${right}`;
  }
  if (CJK_CHARACTER.test(last) || CJK_CHARACTER.test(first)) {
    return `${left}${right}`;
  }
  return `${left} ${right}`;
}

/** Turns an assistant markdown reply into plain text suitable for TTS. */
export function speakableText(markdown: string, max = 4000): string {
  let text = markdown
    .replace(/```[\s\S]*?```/g, " 代码块 ")
    .replace(/```[\s\S]*$/g, " 代码块 ")
    .replace(/`([^`]+)`/g, "$1")
    .replace(/!\[[^\]]*\]\([^)]*\)/g, "")
    .replace(/\[([^\]]+)\]\([^)]*\)/g, "$1")
    .replace(/^#{1,6}\s+/gm, "")
    .replace(/[*_>~|]/g, " ")
    .replace(/^\s*[-+]\s+/gm, " ")
    .replace(/\s+/g, " ")
    .trim();
  if (text.length > max) text = `${text.slice(0, max - 1)}…`;
  return text;
}

/** Maximum characters sent to TTS in one streaming chunk. */
const SPEECH_CHUNK_MAX = 180;

function fenceParity(text: string): number {
  let count = 0;
  let index = 0;
  while ((index = text.indexOf("```", index)) >= 0) {
    count += 1;
    index += 3;
  }
  return count % 2;
}

function speechCut(text: string, final: boolean): number {
  const limit = Math.min(text.length, SPEECH_CHUNK_MAX);
  for (let index = 0; index < limit; index += 1) {
    const char = text[index];
    const sentence =
      "。！？；!?;".includes(char) ||
      char === "\n" ||
      (char === "." &&
        (index + 1 === text.length || /\s/.test(text[index + 1] ?? "")));
    if (!sentence) continue;
    const end = index + 1;
    if (fenceParity(text.slice(0, end)) === 0) return end;
  }
  if (text.length > SPEECH_CHUNK_MAX) {
    const window = text.slice(0, SPEECH_CHUNK_MAX);
    if (fenceParity(window) === 0) {
      const soft = Math.max(
        window.lastIndexOf("，"),
        window.lastIndexOf(","),
        window.lastIndexOf(" "),
      );
      return soft >= 80 ? soft + 1 : SPEECH_CHUNK_MAX;
    }
  }
  return final ? text.length : 0;
}

/**
 * Splits a streaming markdown reply into speakable chunks.
 *
 * `rest` is the incomplete tail that should be fed back with the next delta.
 * Sentence punctuation outside fenced code ends a chunk; very long sentences
 * fall back to a comma/space or hard cut so playback starts before the whole
 * answer is generated.
 */
export function drainSpeechChunks(
  buffer: string,
  final = false,
): { chunks: string[]; rest: string } {
  const chunks: string[] = [];
  let rest = buffer;
  while (rest.length > 0) {
    const cut = speechCut(rest, final);
    if (cut <= 0) break;
    const piece = rest.slice(0, cut);
    rest = rest.slice(cut).replace(/^\s+/, "");
    const spoken = speakableText(piece);
    if (spoken) chunks.push(spoken);
  }
  return { chunks, rest };
}
