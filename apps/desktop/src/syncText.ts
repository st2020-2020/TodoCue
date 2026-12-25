import type { SyncDevice, SyncErrorCode, SyncSnapshot } from "@todocue/shared";

/** What the sync page says, as pure functions. */
const pick = (language: string, zh: string, en: string) => (language === "en" ? en : zh);

/** Why it did not work and what to do about it. */
export function syncProblem(code: SyncErrorCode | "address" | undefined, detail: string, language: string): string {
  switch (code) {
    case "folder": return pick(language, "找不到这个文件夹，或者写不进去。看看网盘程序是不是开着。", "This folder is missing or can’t be written. Check that the cloud drive is running.");
    case "offline": return pick(language, "连不上服务器。联网后会自动再试。", "The server can’t be reached. It is tried again once you are online.");
    case "auth": return pick(language, "账号或密码不对。坚果云这类网盘要填「应用密码」，不是登录密码。", "User name or password refused. Many services want an app password here, not the one you sign in with.");
    case "passphrase": return pick(language, "口令和其他电脑上的不一样。", "This is not the passphrase your other computers use.");
    case "newer": return pick(language, "另一台电脑的 TodoCue 版本更新，先把这台也更新一下。", "Another computer runs a newer TodoCue. Update this one first.");
    case "full": return pick(language, "那边空间满了，腾出一些再试。", "There is no room left there. Free some up and try again.");
    case "address": return pick(language, "地址要完整，以 https:// 开头。", "Give the full address, starting with https://.");
    default: return pick(language, `没有同步成功：${detail}`, `Syncing did not work: ${detail}`);
  }
}

/** "刚刚", "8 分钟前", "今天 09:30", "12月3日 09:30". */
export function ago(at: string, language: string, now = Date.now()): string {
  const minutes = Math.floor((now - Date.parse(at)) / 60_000);
  if (minutes < 1) return pick(language, "刚刚", "just now");
  if (minutes < 60) return pick(language, `${minutes} 分钟前`, `${minutes} min ago`);
  const date = new Date(at), today = date.toDateString() === new Date(now).toDateString();
  const time = new Intl.DateTimeFormat(language, { hour: "2-digit", minute: "2-digit" }).format(date);
  return today ? pick(language, `今天 ${time}`, `today ${time}`) : `${new Intl.DateTimeFormat(language, { month: "short", day: "numeric" }).format(date)} ${time}`;
}

export type SyncMood = "working" | "well" | "failed" | "alone";
export function syncMood(sync: SyncSnapshot): SyncMood {
  if (sync.working && !sync.error) return "working";
  if (sync.error) return "failed";
  return sync.devices.length > 1 ? "well" : "alone";
}
export function syncTitle(sync: SyncSnapshot, language: string): string {
  switch (syncMood(sync)) {
    case "working": return pick(language, "正在同步…", "Syncing…");
    case "failed": return pick(language, "这次没同步上", "The last sync failed");
    case "alone": return pick(language, "这台已经准备好", "This computer is ready");
    case "well": return pick(language, `${sync.devices.length} 台电脑已同步`, `${sync.devices.length} computers in sync`);
  }
}

export function deviceNote(device: SyncDevice, language: string, now = Date.now()): string {
  if (device.self) return pick(language, "这台电脑", "This computer");
  if (device.clockAhead) return pick(language, "它的时间比这台快，请校准", "Its clock is ahead. Please correct it");
  return device.at ? pick(language, `${ago(device.at, language, now)}有改动`, `Last change ${ago(device.at, language, now)}`) : "";
}
