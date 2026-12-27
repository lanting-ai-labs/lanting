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

/** Turns an assistant markdown reply into plain text suitable for TTS. */
export function speakableText(markdown: string, max = 4000): string {
  let text = markdown
    .replace(/```[\s\S]*?```/g, " 代码块 ")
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
