import type { CSSProperties } from "react";
import { platform } from "./platform.js";
export type IconName =
  | "sun"
  | "layers"
  | "alarm"
  | "moon"
  | "leaf"
  | "list"
  | "tools"
  | "calendar"
  | "pin"
  | "more"
  | "close"
  | "back"
  | "check"
  | "plus"
  | "up"
  | "open"
  | "edit"
  | "search"
  | "clock"
  | "folder"
  | "paperclip"
  | "repeat"
  | "bell"
  | "edge"
  | "snooze"
  | "tomorrow"
  | "flag"
  | "priority"
  | "chevron"
  | "settings"
  | "trash"
  | "skip"
  | "download"
  | "power"
  | "globe"
  | "timeline"
  | "sparkle"
  | "keyboard"
  | "tray"
  | "cloud"
  | "laptop";
const paths: Record<IconName, string> = {
  sun: "M16 12a4 4 0 1 1-8 0 4 4 0 0 1 8 0ZM12 2v2m0 16v2M2 12h2m16 0h2M5 5l1.5 1.5m11 11L19 19M5 19l1.5-1.5m11-11L19 5",
  layers: "M12 4l8 4-8 4-8-4zM4 12l8 4 8-4M4 16l8 4 8-4",
  alarm: "M12 6a7 7 0 1 0 0 14 7 7 0 0 0 0-14M12 9.5V13l2.5 1.5M4.5 5.8L7 3.7M19.5 5.8L17 3.7",
  moon: "M19.5 14.2A8 8 0 0 1 9.8 4.5a8 8 0 1 0 9.7 9.7Z",
  leaf: "M9 19c6.5 0 11-4.5 11-14C10.5 5 5.5 8.5 5.5 14.5 5.5 17 7 19 9 19zM4 21c1.5-4.5 4.5-7.8 9-10",
  list: "M9 6h12M9 12h12M9 18h12M3 6h1M3 12h1M3 18h1",
  tools: "M4 4h6v6H4zM14 4h6v6h-6zM4 14h6v6H4zM14 14h6v6h-6z",
  calendar:
    "M6 3v4m12-4v4M4 9h16M5 5h14a1 1 0 0 1 1 1v14H4V6a1 1 0 0 1 1-1M8 12h1m3 0h1m3 0h1m-9 4h1m3 0h1m3 0h1",
  pin: "M9 3h6m-5 0v6l-4 5v1h12v-1l-4-5V3M12 15v7",
  more: "M5 12h.01M12 12h.01M19 12h.01",
  close: "M6 6l12 12M18 6L6 18",
  back: "M15 5l-7 7 7 7",
  check: "M5 12l4 4L19 6",
  plus: "M12 5v14M5 12h14",
  up: "M12 20V4M5 11l7-7 7 7",
  open: "M6 18L18 6M6 6h12v12",
  edit: "M14 5l5 5M4 20l5-1L20 8l-4-4L5 15l-1 5M12 4H4v16h16v-8",
  search: "M10 3a7 7 0 1 0 0 14 7 7 0 0 0 0-14M15 15l6 6",
  clock: "M12 3a9 9 0 1 0 0 18 9 9 0 0 0 0-18M12 7v5l3 2",
  folder: "M3 6h7l2 2h9v12H3V6",
  cloud: "M7.2 18.5a4.2 4.2 0 0 1-.6-8.36A5.7 5.7 0 0 1 17.5 9.1a4.75 4.75 0 0 1-.4 9.4z",
  laptop: "M7 5h10a2 2 0 0 1 2 2v8.5H5V7a2 2 0 0 1 2-2ZM2.5 18.5h19",
  paperclip:
    "M9 15l7-7a2 2 0 0 1 3 3L9 21a5 5 0 0 1-7-7L14 2a4 4 0 0 1 6 6L8 20",
  repeat: "M4 8h15l-4-4m4 4-4 4M20 16H5l4 4m-4-4 4-4",
  bell: "M6 16V9a6 6 0 0 1 12 0v7l2 2H4l2-2M9 21h6",
  edge: "M4 4h16a1 1 0 0 1 1 1v14a1 1 0 0 1-1 1H4a1 1 0 0 1-1-1V5a1 1 0 0 1 1-1ZM16 8v8",
  snooze: "M4 5h8l-8 8h8M14 13h6l-6 6h6",
  tomorrow: "M5 5v5a4 4 0 0 0 4 4h10m-5-5 5 5-5 5",
  flag: "M5 22V3h13l-2 5 2 5H5",
  priority: "M12 3v12M12 21h.01",
  chevron: "M9 5l7 7-7 7",
  settings:
    "M12 8a4 4 0 1 0 0 8 4 4 0 0 0 0-8M12 2v3m0 14v3M2 12h3m14 0h3M5 5l2 2m10 10 2 2M5 19l2-2M17 7l2-2",
  trash: "M4 7h16M10 7V4h4v3M6 7l1 13h10l1-13M10 11v5M14 11v5",
  skip: "M5 5l9 7-9 7V5M18 5v14",
  download: "M12 4v11m-5-5 5 5 5-5M5 20h14",
  power: "M12 3v8M7 6.5a7 7 0 1 0 10 0",
  timeline: "M6 3v18M10 5h9v5h-9zM10 14h6v5h-6z",
  sparkle: "M12 3l1.8 5.2L19 10l-5.2 1.8L12 17l-1.8-5.2L5 10l5.2-1.8zM18.5 15.5l.6 1.9 1.9.6-1.9.6-.6 1.9-.6-1.9-1.9-.6 1.9-.6z",
  keyboard: "M3 6h18v12H3zM7 10h.01M11 10h.01M15 10h.01M7 14h10",
  tray: "M3 13l3-8h12l3 8v6H3zM3 13h5l1 2h6l1-2h5",
  globe: "M12 3a9 9 0 1 0 0 18 9 9 0 0 0 0-18M3.5 12h17M12 3c2.4 2.5 3.6 5.5 3.6 9s-1.2 6.5-3.6 9M12 3c-2.4 2.5-3.6 5.5-3.6 9s1.2 6.5 3.6 9",
};
/** The Windows panel is all round corners and cards: the same signs, drawn softer. */
const soft: Partial<Record<IconName, string>> = {
  sun: "M16 12a4 4 0 1 1-8 0 4 4 0 0 1 8 0ZM12 3v1.5M12 19.5V21M3 12h1.5M19.5 12H21M5.6 5.6l1.1 1.1M17.3 17.3l1.1 1.1M5.6 18.4l1.1-1.1M17.3 6.7l1.1-1.1",
  list: "M9 6.5h11M9 12h11M9 17.5h11M4.5 6.5h.01M4.5 12h.01M4.5 17.5h.01",
  tools: "M6 4h3a2 2 0 0 1 2 2v3a2 2 0 0 1-2 2H6a2 2 0 0 1-2-2V6a2 2 0 0 1 2-2ZM15 4h3a2 2 0 0 1 2 2v3a2 2 0 0 1-2 2h-3a2 2 0 0 1-2-2V6a2 2 0 0 1 2-2ZM6 13h3a2 2 0 0 1 2 2v3a2 2 0 0 1-2 2H6a2 2 0 0 1-2-2v-3a2 2 0 0 1 2-2ZM15 13h3a2 2 0 0 1 2 2v3a2 2 0 0 1-2 2h-3a2 2 0 0 1-2-2v-3a2 2 0 0 1 2-2Z",
  calendar: "M7 5h10a3 3 0 0 1 3 3v9a3 3 0 0 1-3 3H7a3 3 0 0 1-3-3V8a3 3 0 0 1 3-3ZM4 10h16M8.5 3v4M15.5 3v4",
  check: "M5.5 12.5l4.2 4.2 8.8-9.2",
  close: "M6.5 6.5l11 11M17.5 6.5l-11 11",
  back: "M14.5 6l-6 6 6 6",
  chevron: "M9.5 6l6 6-6 6",
  edit: "M4.5 19.5l.8-4L15.7 5.1a2 2 0 0 1 2.8 0l.4.4a2 2 0 0 1 0 2.8L8.5 18.7l-4 .8ZM14 7l3 3",
  search: "M11 5a6 6 0 1 0 0 12 6 6 0 0 0 0-12M20 20l-4.5-4.5",
  clock: "M12 4a8 8 0 1 0 0 16 8 8 0 0 0 0-16M12 7.5V12l3 2",
  folder: "M4 7.5A2.5 2.5 0 0 1 6.5 5h3l2 2.5h6A2.5 2.5 0 0 1 20 10v6.5a2.5 2.5 0 0 1-2.5 2.5h-11A2.5 2.5 0 0 1 4 16.5z",
  bell: "M6 10a6 6 0 0 1 12 0c0 5 2 6 2 7H4c0-1 2-2 2-7zM10 20.2a2.4 2.4 0 0 0 4 0",
  edge: "M7 4h10a3 3 0 0 1 3 3v10a3 3 0 0 1-3 3H7a3 3 0 0 1-3-3V7a3 3 0 0 1 3-3ZM9.5 8h5",
  flag: "M6 21V4.5M6 5c4-2.5 7 2 12 0v9c-5 2-8-2.5-12 0",
  repeat: "M19.5 12a7.5 7.5 0 1 1-2.2-5.3M19.5 4v4.5H15",
  trash: "M5 7h14M10 7V5a1 1 0 0 1 1-1h2a1 1 0 0 1 1 1v2M7 7l.8 11a2 2 0 0 0 2 2h4.4a2 2 0 0 0 2-2L17 7M10.5 11v5M13.5 11v5",
  timeline: "M5 4v16M9 7h7M9 12h11M9 17h5",
  tomorrow: "M5 12h13M13 6.5l5.5 5.5-5.5 5.5",
  settings: "M4 8h9M17 8h3M4 16h3M11 16h9M15 5.8a2.2 2.2 0 1 0 0 4.4 2.2 2.2 0 0 0 0-4.4M9 13.8a2.2 2.2 0 1 0 0 4.4 2.2 2.2 0 0 0 0-4.4",
};
const drawn = platform === "windows" ? { ...paths, ...soft } : paths;
export function Icon({
  name,
  size = 14,
  style,
}: {
  name: IconName;
  size?: number;
  style?: CSSProperties;
}) {
  return (
    <svg
      width={size}
      height={size}
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      strokeWidth={name === "more" ? (platform === "windows" ? 2.8 : 4) : platform === "windows" ? 1.8 : 1.65}
      strokeLinecap="round"
      strokeLinejoin="round"
      aria-hidden="true"
      className="icon"
      style={style}
    >
      <path d={drawn[name]} />
    </svg>
  );
}
