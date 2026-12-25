import path from "node:path";
import { TodoCueError, type PhoneChannel, type PhoneSnapshot, type UpdatePhoneInput } from "@todocue/shared";
import { readJsonFile, writeSecretJson } from "./jsonFile.js";
import { notificationContent } from "./reminderPolicy.js";
import type { NotificationPayload } from "./notifier.js";

/**
 * Reminders on the phone, through a push service the person picks. Off until they turn it on: this is
 * the only thing TodoCue sends to anyone else's server. The address is a secret (whoever has it can
 * write to that phone), so it stays in `phone.json` and is never logged, exported or read back.
 */
export const PHONE_FILE = "phone.json";

export interface PhoneSettings {
  enabled: boolean;
  address: string | null;
  hideTitles: boolean;
  /** Only when nobody has touched the computer for a while (Windows runtime). */
  whenAway: boolean;
}
export interface PhonePush {
  url: string;
  body: string;
}
export type PhoneResult = PhoneSnapshot["last"];

interface Address {
  text: string;
  origin: string;
  host: string;
  path: string;
  query: string;
}

const refuse = (message: string) => TodoCueError.validation(message, { field: "address" });

/** Hosts that stay on this computer or the local network, where plain http is acceptable. */
export function isLocalHost(host: string): boolean {
  if (host === "localhost" || host.endsWith(".local")) return true;
  const [a, b, ...rest] = host.split(".").map((part) => (/^\d{1,3}$/.test(part) ? Number(part) : NaN));
  if (rest.length !== 2 || [a, b, ...rest].some((part) => Number.isNaN(part))) return false;
  return a === 127 || a === 10 || (a === 192 && b === 168) || (a === 172 && b! >= 16 && b! <= 31);
}

/** An address as pasted: a link, or just a Server酱 key. */
export function phoneAddress(input: string): Address {
  let text = input.trim();
  if (/^SCT[A-Za-z0-9]{8,}$/.test(text)) text = `https://sctapi.ftqq.com/${text}.send`;
  const third = /^sctp(\d+)t[A-Za-z0-9]+$/.exec(text);
  if (third) text = `https://${third[1]}.push.ft07.com/send/${text}.send`;
  const match = /^(https?):\/\/([A-Za-z0-9.-]+)(:\d{1,5})?(\/[^\s?#]*)?(\?[^\s#]*)?$/.exec(text);
  if (!match) throw refuse("Paste the full address from the push service, starting with https://");
  const [, scheme, name, port = "", at = "/", query = ""] = match;
  const host = name!.toLowerCase();
  if (scheme === "http" && !isLocalHost(host)) throw refuse("The address must start with https://");
  const address = { text, origin: `${scheme}://${host}${port}`, host, path: at, query };
  if (!complete(address)) throw refuse("This address is incomplete; copy it again from the push service");
  return address;
}

export function phoneChannel({ host }: Pick<Address, "host">): PhoneChannel {
  if (host === "api.day.app") return "bark";
  if (host === "qyapi.weixin.qq.com") return "wecom";
  if (host === "open.feishu.cn" || host === "open.larksuite.com") return "feishu";
  if (host === "oapi.dingtalk.com") return "dingtalk";
  if (host === "sctapi.ftqq.com" || host.endsWith(".push.ft07.com")) return "serverchan";
  return "ntfy";
}

function complete(address: Address): boolean {
  switch (phoneChannel(address)) {
    case "bark": return /^\/[A-Za-z0-9_-]+/.test(address.path);
    case "wecom": return address.path === "/cgi-bin/webhook/send" && /[?&]key=[^&]+/.test(address.query);
    case "feishu": return /^\/open-apis\/bot\/v2\/hook\/[^/]+$/.test(address.path);
    case "dingtalk": return address.path === "/robot/send" && /[?&]access_token=[^&]+/.test(address.query);
    case "serverchan": return /\/[A-Za-z0-9]+\.send$/.test(address.path);
    case "ntfy": return /\/[A-Za-z0-9_-]{1,64}$/.test(address.path) && !address.query;
  }
}

/** One request to the service: every one of them takes a small JSON body. */
export function phoneRequest(input: string, title: string, body: string, urgent: boolean): PhonePush {
  const address = phoneAddress(input);
  const channel = phoneChannel(address);
  // The name comes first so a DingTalk robot can require it as its keyword.
  const text = `TodoCue：${title}${body ? `\n${body}` : ""}`;
  const cut = address.path.lastIndexOf("/");
  const [url, value]: [string, object] = {
    bark: () => [`${address.origin}/push`, { device_key: address.path.split("/")[1], title, body, group: "TodoCue", level: urgent ? "timeSensitive" : "active" }] as [string, object],
    ntfy: () => [`${address.origin}${address.path.slice(0, cut) || "/"}`, { topic: address.path.slice(cut + 1), title, message: body || title, priority: urgent ? 5 : 3 }] as [string, object],
    wecom: () => [address.text, { msgtype: "text", text: { content: text } }] as [string, object],
    dingtalk: () => [address.text, { msgtype: "text", text: { content: text } }] as [string, object],
    feishu: () => [address.text, { msg_type: "text", content: { text } }] as [string, object],
    serverchan: () => [address.text, { title: [...title].slice(0, 32).join(""), desp: body }] as [string, object],
  }[channel]();
  return { url, body: JSON.stringify(value) };
}

/** The services answer 200 even when they refuse, with a code in the body. Throws what went wrong. */
export function phoneAccepted(status: number, text: string): void {
  let reply: Record<string, unknown> = {};
  try {
    const parsed: unknown = JSON.parse(text);
    if (parsed && typeof parsed === "object") reply = parsed as Record<string, unknown>;
  } catch {
    // Not JSON: the status decides.
  }
  const code = [reply.errcode, reply.code, reply.StatusCode].find((value) => typeof value === "number") as number | undefined;
  if (status >= 200 && status < 300 && (code === undefined || code === 0 || code === 200)) return;
  const message = [reply.errmsg, reply.msg, reply.message, reply.error].find((value) => typeof value === "string" && value) as string | undefined;
  throw new Error(`${status >= 200 && status < 300 ? `code ${code}` : `HTTP ${status}`}${message ? `: ${message.slice(0, 120)}` : ""}`);
}

const DEFAULTS: PhoneSettings = { enabled: false, address: null, hideTitles: false, whenAway: true };

export function phoneSettings(home: string): PhoneSettings {
  const saved = readJsonFile<Partial<PhoneSettings>>(path.join(home, PHONE_FILE));
  const flag = (key: "enabled" | "hideTitles" | "whenAway") => (typeof saved?.[key] === "boolean" ? saved[key] : DEFAULTS[key]);
  const address = typeof saved?.address === "string" ? saved.address : null;
  return { enabled: flag("enabled") && !!address, address, hideTitles: flag("hideTitles"), whenAway: flag("whenAway") };
}

export function updatePhone(home: string, input: UpdatePhoneInput): PhoneSettings {
  const next = { ...phoneSettings(home), ...input };
  if (input.address !== undefined) {
    next.address = input.address?.trim() ? phoneAddress(input.address).text : null;
    if (!next.address) next.enabled = false;
  }
  if (next.enabled && !next.address) throw refuse("Add an address first");
  writeSecretJson(path.join(home, PHONE_FILE), next);
  return next;
}

export function phoneSnapshot({ enabled, address, hideTitles, whenAway }: PhoneSettings, last: PhoneResult): PhoneSnapshot {
  const parsed = address ? phoneAddress(address) : null;
  return {
    enabled, hideTitles, whenAway, awaySupported: false, last,
    channel: parsed && phoneChannel(parsed),
    address: parsed && `${parsed.host}/…${parsed.text.replace(/\.send$/, "").slice(-4)}`,
  };
}

/** The reminder as the phone gets it, or null while phone reminders are off. */
export function phonePush(home: string, payload: NotificationPayload, urgent: boolean): PhonePush | null {
  const { enabled, address, hideTitles } = phoneSettings(home);
  if (!enabled || !address) return null;
  const { title, subtitle, body, english } = notificationContent(payload, hideTitles);
  const language = readJsonFile<{ language?: unknown }>(path.join(home, "desktop-preview-settings.json"))?.language;
  const text = language === "en" ? { title: english?.title ?? title, subtitle: english?.subtitle ?? subtitle, body: english?.body ?? body } : { title, subtitle, body };
  return phoneRequest(address, text.title, [text.subtitle, text.body].filter(Boolean).join("\n"), urgent);
}

/** What the test button sends. */
export function phoneTest(home: string, english: boolean): PhonePush {
  const { address } = phoneSettings(home);
  if (!address) throw refuse("Add an address first");
  return english ? phoneRequest(address, "Phone reminders are on", "Reminders from your computer will show up here.", false)
    : phoneRequest(address, "手机提醒已接通", "电脑上的提醒会发到这里。", false);
}
