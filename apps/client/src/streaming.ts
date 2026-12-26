export type StreamingMode = "webcodecs" | "jpeg";

/** Whether the current runtime exposes the WebCodecs decoder APIs. */
export function supportsWebCodecs(): boolean {
  return typeof globalThis !== "undefined" && "VideoDecoder" in globalThis;
}

/** Chooses WebCodecs when available, otherwise the required JPEG fallback. */
export function selectStreamingMode(): StreamingMode {
  return supportsWebCodecs() ? "webcodecs" : "jpeg";
}

/** Builds a same-origin WebSocket URL for a computer stream channel. */
export function computerStreamUrl(
  computerId: string,
  baseUrl: string,
): string {
  const base = baseUrl.replace(/\/+$/, "");
  const wsBase = base.replace(/^https:/i, "wss:").replace(/^http:/i, "ws:");
  return `${wsBase}/computers/${encodeURIComponent(computerId)}/stream`;
}

/** Builds the authenticated playback page embedded by WebView. */
export function computerDesktopPageUrl(
  computerId: string,
  token: string,
  baseUrl: string,
): string {
  const base = baseUrl.replace(/\/+$/, "");
  return `${base}/computers/${encodeURIComponent(computerId)}/desktop?token=${encodeURIComponent(token)}`;
}
