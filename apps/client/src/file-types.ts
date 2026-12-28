export function isDocumentMime(mime: string, name: string): boolean {
  const normalized = mime.toLowerCase();
  if (
    [
      "application/pdf",
      "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
      "application/vnd.openxmlformats-officedocument.presentationml.presentation",
      "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
    ].includes(normalized)
  ) {
    return true;
  }
  return /\.(pdf|docx|pptx|xlsx)$/i.test(name);
}

export function documentMime(mime: string, name: string): string {
  const normalized = mime.toLowerCase();
  if (normalized && normalized !== "application/octet-stream") return normalized;
  const extension = name.toLowerCase().split(".").pop() ?? "";
  switch (extension) {
    case "pdf":
      return "application/pdf";
    case "docx":
      return "application/vnd.openxmlformats-officedocument.wordprocessingml.document";
    case "pptx":
      return "application/vnd.openxmlformats-officedocument.presentationml.presentation";
    case "xlsx":
      return "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet";
    case "html":
    case "htm":
      return "text/html";
    case "md":
      return "text/markdown";
    case "json":
      return "application/json";
    case "yaml":
    case "yml":
      return "application/yaml";
    case "csv":
      return "text/csv";
    default:
      return normalized || "text/plain";
  }
}

export function audioMime(mime: string, name: string): string {
  const normalized = mime.toLowerCase();
  if (normalized.startsWith("audio/")) return normalized;
  const extension = name.toLowerCase().split(".").pop() ?? "";
  switch (extension) {
    case "mp3":
      return "audio/mpeg";
    case "wav":
      return "audio/wav";
    case "m4a":
      return "audio/mp4";
    case "ogg":
      return "audio/ogg";
    case "webm":
      return "audio/webm";
    case "flac":
      return "audio/flac";
    case "aac":
      return "audio/aac";
    default:
      return normalized || "audio/mpeg";
  }
}

export function libraryFileMime(mime: string, name: string): string {
  const normalized = mime.toLowerCase();
  const extension = name.toLowerCase().split(".").pop() ?? "";
  if (
    normalized.startsWith("audio/") ||
    ["mp3", "wav", "m4a", "ogg", "webm", "flac", "aac"].includes(extension)
  ) {
    return audioMime(normalized, name);
  }
  if (normalized.startsWith("image/")) return normalized;
  return documentMime(normalized, name);
}
