import { Image, token } from "nsh";

export type UiIconName =
  | "activity"
  | "archive"
  | "arrow-up"
  | "arrow-down-to-line"
  | "arrow-up-to-line"
  | "audio-lines"
  | "bell"
  | "bookmark"
  | "bot"
  | "brain"
  | "chevron-down"
  | "chevron-up"
  | "clapperboard"
  | "clock"
  | "code"
  | "copy"
  | "download"
  | "file-text"
  | "folder"
  | "folder-input"
  | "folder-plus"
  | "graduation-cap"
  | "image"
  | "images"
  | "import"
  | "library"
  | "lock"
  | "key-round"
  | "message-square"
  | "mic"
  | "monitor"
  | "more"
  | "music"
  | "panel-left"
  | "panel-right"
  | "panel-top"
  | "paperclip"
  | "pencil"
  | "pin"
  | "plug"
  | "plus"
  | "power"
  | "refresh-cw"
  | "search"
  | "send"
  | "settings"
  | "share"
  | "shield"
  | "shopping-bag"
  | "sparkles"
  | "square"
  | "square-pen"
  | "terminal"
  | "thumbs-down"
  | "thumbs-up"
  | "trash"
  | "user"
  | "users"
  | "video"
  | "volume-2"
  | "wand-sparkles"
  | "x";

const PATHS: Record<UiIconName, string> = {
  activity:
    '<path d="M22 12h-4l-3 9L9 3l-3 9H2"/>',
  archive:
    '<rect width="20" height="5" x="2" y="3" rx="1"/><path d="M4 8v11a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V8M10 12h4"/>',
  "arrow-up":
    '<path d="m5 12 7-7 7 7M12 19V5"/>',
  "arrow-down-to-line":
    '<path d="M5 21h14M12 3v16M6 13l6 6 6-6"/>',
  "arrow-up-to-line":
    '<path d="M5 3h14M18 10l-6-6-6 6M12 4v16"/>',
  "audio-lines":
    '<path d="M2 10v3M6 6v11M10 3v18M14 8v7M18 5v13M22 10v3"/>',
  bell:
    '<path d="M10.3 21a2 2 0 0 0 3.4 0M18 8a6 6 0 0 0-12 0c0 7-3 7-3 9h18c0-2-3-2-3-9"/>',
  bookmark:
    '<path d="m19 21-7-4-7 4V5a2 2 0 0 1 2-2h10a2 2 0 0 1 2 2Z"/>',
  bot:
    '<rect width="18" height="12" x="3" y="8" rx="2"/><path d="M12 4V2M8 14h.01M16 14h.01M9 20h6"/><circle cx="12" cy="4" r="1"/>',
  brain:
    '<path d="M9.5 4A2.5 2.5 0 0 0 7 6.5v.2A2.8 2.8 0 0 0 4.5 9.4c0 1 .5 1.9 1.3 2.4a2.9 2.9 0 0 0 1.7 4.7A2.5 2.5 0 0 0 10 19V5a1 1 0 0 0-1-1ZM14.5 4A2.5 2.5 0 0 1 17 6.5v.2a2.8 2.8 0 0 1 2.5 2.7c0 1-.5 1.9-1.3 2.4a2.9 2.9 0 0 1-1.7 4.7A2.5 2.5 0 0 1 14 19V5a1 1 0 0 1 .5-1Z"/>',
  "chevron-down":
    '<path d="m6 9 6 6 6-6"/>',
  "chevron-up":
    '<path d="m18 15-6-6-6 6"/>',
  clapperboard:
    '<path d="M20.2 6 3 11l-.9-2.4c-.3-1.1.3-2.2 1.3-2.5l13.5-4c1.1-.3 2.2.3 2.5 1.3ZM6.2 5.3l3.1 3.9M12.4 3.4l3.1 4M3 11h18v8a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2Z"/>',
  clock:
    '<circle cx="12" cy="12" r="9"/><path d="M12 7v5l3 2"/>',
  code:
    '<path d="m16 18 6-6-6-6M8 6l-6 6 6 6M14.5 4l-5 16"/>',
  copy:
    '<rect width="14" height="14" x="8" y="8" rx="2"/><path d="M4 16a2 2 0 0 1-2-2V4a2 2 0 0 1 2-2h10a2 2 0 0 1 2 2"/>',
  download:
    '<path d="M21 15v4a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2v-4M7 10l5 5 5-5M12 15V3"/>',
  "file-text":
    '<path d="M14 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V8ZM14 2v6h6M8 13h8M8 17h8M8 9h2"/>',
  folder:
    '<path d="M20 20a2 2 0 0 0 2-2V8a2 2 0 0 0-2-2h-7.9a2 2 0 0 1-1.7-.9l-.8-1.2A2 2 0 0 0 7.9 3H4a2 2 0 0 0-2 2v13a2 2 0 0 0 2 2Z"/>',
  "folder-input":
    '<path d="M2 9V5a2 2 0 0 1 2-2h3.9a2 2 0 0 1 1.7.9l.8 1.2a2 2 0 0 0 1.7.9H20a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2h-8M2 13h10M9 10l3 3-3 3"/>',
  "folder-plus":
    '<path d="M12 10v6M9 13h6M20 20a2 2 0 0 0 2-2V8a2 2 0 0 0-2-2h-7.9a2 2 0 0 1-1.7-.9l-.8-1.2A2 2 0 0 0 7.9 3H4a2 2 0 0 0-2 2v13a2 2 0 0 0 2 2Z"/>',
  "graduation-cap":
    '<path d="M22 10 12 5 2 10l10 5ZM6 12v5c3.5 2 8.5 2 12 0v-5M22 10v6"/>',
  image:
    '<rect width="18" height="18" x="3" y="3" rx="2"/><circle cx="9" cy="9" r="2"/><path d="m21 15-5-5L5 21"/>',
  images:
    '<path d="M18 22H4a2 2 0 0 1-2-2V6M22 16V4a2 2 0 0 0-2-2H8a2 2 0 0 0-2 2v12a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2Z"/><circle cx="12" cy="8" r="1.5"/><path d="m22 15-4-4-8 8"/>',
  import:
    '<path d="M12 3v12M7 10l5 5 5-5M5 21h14"/>',
  library:
    '<path d="m16 6 4 14M12 6v14M8 8v12M4 4v16"/>',
  lock:
    '<rect width="18" height="11" x="3" y="11" rx="2"/><path d="M7 11V7a5 5 0 0 1 10 0v4"/>',
  "key-round":
    '<circle cx="8" cy="15" r="4"/><path d="m11 12 9-9M17 6l3 3M14 9l2 2"/>',
  "message-square":
    '<path d="M21 15a2 2 0 0 1-2 2H7l-4 4V5a2 2 0 0 1 2-2h14a2 2 0 0 1 2 2Z"/>',
  mic:
    '<path d="M12 2a3 3 0 0 0-3 3v7a3 3 0 0 0 6 0V5a3 3 0 0 0-3-3ZM19 10v2a7 7 0 0 1-14 0v-2M12 19v3"/>',
  monitor:
    '<rect width="20" height="14" x="2" y="3" rx="2"/><path d="M8 21h8M12 17v4"/>',
  more:
    '<circle cx="5" cy="12" r="1"/><circle cx="12" cy="12" r="1"/><circle cx="19" cy="12" r="1"/>',
  music:
    '<path d="M9 18V5l12-2v13"/><circle cx="6" cy="18" r="3"/><circle cx="18" cy="16" r="3"/>',
  "panel-left":
    '<rect width="18" height="18" x="3" y="3" rx="2"/><path d="M9 3v18"/>',
  "panel-right":
    '<rect width="18" height="18" x="3" y="3" rx="2"/><path d="M15 3v18"/>',
  "panel-top":
    '<rect width="18" height="18" x="3" y="3" rx="2"/><path d="M3 9h18"/>',
  paperclip:
    '<path d="m21.4 11.1-9.2 9.2a6 6 0 0 1-8.5-8.5l9.5-9.5a4 4 0 0 1 5.7 5.7l-9.5 9.5a2 2 0 0 1-2.8-2.8l8.8-8.8"/>',
  pencil:
    '<path d="M17 3a2.8 2.8 0 0 1 4 4L7.5 20.5 2 22l1.5-5.5ZM15 5l4 4"/>',
  pin:
    '<path d="M12 17v5M9 10.8V4h6v6.8l2 2.2H7Z"/>',
  plug:
    '<path d="M12 22v-5M9 8V2M15 8V2M18 8v5a6 6 0 0 1-12 0V8Z"/>',
  plus:
    '<path d="M5 12h14M12 5v14"/>',
  power:
    '<path d="M12 2v10M18.4 6.6a9 9 0 1 1-12.8 0"/>',
  "refresh-cw":
    '<path d="M21 12a9 9 0 0 0-15.5-6.2L3 8M3 3v5h5M3 12a9 9 0 0 0 15.5 6.2L21 16M21 21v-5h-5"/>',
  search:
    '<circle cx="11" cy="11" r="8"/><path d="m21 21-4.3-4.3"/>',
  send:
    '<path d="m22 2-7 20-4-9-9-4Z"/><path d="M22 2 11 13"/>',
  settings:
    '<path d="M12 15.5a3.5 3.5 0 1 0 0-7 3.5 3.5 0 0 0 0 7Z"/><path d="M19.4 15a1.7 1.7 0 0 0 .3 1.9l.1.1-2.8 2.8-.1-.1a1.7 1.7 0 0 0-1.9-.3 1.7 1.7 0 0 0-1 1.6v.2h-4V21a1.7 1.7 0 0 0-1-1.6 1.7 1.7 0 0 0-1.9.3l-.1.1L4.2 17l.1-.1a1.7 1.7 0 0 0 .3-1.9A1.7 1.7 0 0 0 3 14H2.8v-4H3a1.7 1.7 0 0 0 1.6-1 1.7 1.7 0 0 0-.3-1.9L4.2 7 7 4.2l.1.1A1.7 1.7 0 0 0 9 4.6a1.7 1.7 0 0 0 1-1.6v-.2h4V3a1.7 1.7 0 0 0 1 1.6 1.7 1.7 0 0 0 1.9-.3l.1-.1L19.8 7l-.1.1a1.7 1.7 0 0 0-.3 1.9 1.7 1.7 0 0 0 1.6 1h.2v4H21a1.7 1.7 0 0 0-1.6 1Z"/>',
  share:
    '<circle cx="18" cy="5" r="3"/><circle cx="6" cy="12" r="3"/><circle cx="18" cy="19" r="3"/><path d="m8.6 13.5 6.8 4M15.4 6.5l-6.8 4"/>',
  shield:
    '<path d="M12 22s8-4 8-10V5l-8-3-8 3v7c0 6 8 10 8 10Z"/><path d="m9 12 2 2 4-4"/>',
  "shopping-bag":
    '<path d="M6 2 3 6v14a2 2 0 0 0 2 2h14a2 2 0 0 0 2-2V6l-3-4ZM3 6h18M16 10a4 4 0 0 1-8 0"/>',
  sparkles:
    '<path d="m12 3-1.9 5.1L5 10l5.1 1.9L12 17l1.9-5.1L19 10l-5.1-1.9ZM5 3v4M3 5h4M19 17v4M17 19h4"/>',
  square:
    '<rect width="14" height="14" x="5" y="5" rx="2"/>',
  "square-pen":
    '<path d="M12 3H5a2 2 0 0 0-2 2v14a2 2 0 0 0 2 2h14a2 2 0 0 0 2-2v-7"/><path d="M18.4 2.6a1 1 0 0 1 3 3L12.4 14.6a2 2 0 0 1-.9.5l-2.8.8a.5.5 0 0 1-.6-.6l.8-2.8a2 2 0 0 1 .5-.9Z"/>',
  terminal:
    '<path d="m4 17 6-5-6-5M12 19h8"/>',
  "thumbs-down":
    '<path d="M17 14V2M7 2v12l4 8a2 2 0 0 0 3.5-1.3L13 14h5a2 2 0 0 0 2-2.3l-1.2-7A2 2 0 0 0 16.8 3H7M7 14H4a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h3"/>',
  "thumbs-up":
    '<path d="M7 10v12M15 5.9 14 10h5.5a2 2 0 0 1 2 2.4l-1.4 7A2 2 0 0 1 18.1 21H7V10l4-8a2 2 0 0 1 4 1.9Z"/>',
  trash:
    '<path d="M3 6h18M8 6V4h8v2M19 6l-1 14H6L5 6M10 11v5M14 11v5"/>',
  user:
    '<path d="M20 21a8 8 0 0 0-16 0"/><circle cx="12" cy="7" r="4"/>',
  users:
    '<path d="M16 21v-2a4 4 0 0 0-4-4H6a4 4 0 0 0-4 4v2"/><circle cx="9" cy="7" r="4"/><path d="M22 21v-2a4 4 0 0 0-3-3.9M16 3.1a4 4 0 0 1 0 7.8"/>',
  video:
    '<path d="m16 13 5 3V8l-5 3M14 6H4a2 2 0 0 0-2 2v8a2 2 0 0 0 2 2h10a2 2 0 0 0 2-2V8a2 2 0 0 0-2-2Z"/>',
  "volume-2":
    '<path d="M11 5 6 9H2v6h4l5 4ZM15.5 8.5a5 5 0 0 1 0 7M18.5 5.5a9 9 0 0 1 0 13"/>',
  "wand-sparkles":
    '<path d="m15 4 5 5L7 22l-5-5ZM3 3v4M1 5h4M19 16v4M17 18h4M12 2l1.2 2.8L16 6l-2.8 1.2L12 10l-1.2-2.8L8 6l2.8-1.2Z"/>',
  x:
    '<path d="M18 6 6 18M6 6l12 12"/>',
};

export function UiIcon(props: {
  name: UiIconName;
  size?: number;
  color?: string;
  strokeWidth?: number;
}) {
  const size = props.size ?? 18;
  const color = props.color ?? token("muted-foreground");
  const strokeWidth = props.strokeWidth ?? 1.8;
  const svg =
    `<svg xmlns="http://www.w3.org/2000/svg" width="${size}" height="${size}" viewBox="0 0 24 24" fill="none" stroke="${color}" stroke-width="${strokeWidth}" stroke-linecap="round" stroke-linejoin="round">` +
    PATHS[props.name] +
    "</svg>";
  return (
    <Image
      src={`data:image/svg+xml;charset=utf-8,${encodeURIComponent(svg)}`}
      style={{ width: size, height: size }}
    />
  );
}
