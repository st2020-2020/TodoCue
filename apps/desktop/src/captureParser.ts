import { DateTime } from "luxon";
import { CreateTaskInput, nextOccurrence, type ContextInfo, type Priority, type RecurrenceRule } from "@todocue/shared";
import { dayLabel, ruleLabel } from "./dates.js";

export type CaptureClock = Pick<ContextInfo, "now" | "timezone">;
export interface CaptureDraft {
  title: string;
  notes: string;
  project: string;
  priority: Priority;
  estimate: string;
  kind: "plan" | "due" | RecurrenceRule["kind"];
  /** Repeating every so many days: how many. */
  every?: number;
  /** Repeating on the last day of each month instead of on `date`'s. */
  monthEnd?: boolean;
  date: string;
  time: string;
  remind: boolean;
  timezone: string;
  relativeInstant?: string;
}

const weekdays = ["monday", "tuesday", "wednesday", "thursday", "friday", "saturday", "sunday"];
const priorities: Record<string, Priority> = {
  高: "high", 中: "medium", 低: "low", high: "high", medium: "medium", low: "low", urgent: "high",
};

const months = ["jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec"];

/** The rule a draft repeats by, taken from its date; null when it happens once. */
export function captureRule({ kind, date, every = 2, monthEnd }: Pick<CaptureDraft, "kind" | "date" | "every" | "monthEnd">): RecurrenceRule | null {
  const [, month, day] = date.split("-").map(Number);
  switch (kind) {
    case "plan": case "due": return null;
    case "weekly": return { kind, weekdays: [new Date(`${date}T00:00:00Z`).getUTCDay() || 7] };
    case "interval": return { kind, days: every };
    case "monthly": return { kind, day: monthEnd ? 31 : day! };
    case "yearly": return { kind, month: month!, day: day! };
    default: return { kind };
  }
}

function minutes(amount: string, unit: string): number {
  return (amount === "半" ? 0.5 : Number(amount)) * (/^(?:小时|钟头|h)/i.test(unit) ? 60 : 1);
}

function hourNumber(text: string) {
  if (/^\d+$/.test(text)) return Number(text);
  const digits = "零一二三四五六七八九";
  const [tens, ones] = text.replace("两", "二").split("十");
  if (ones === undefined) return digits.indexOf(tens!);
  return (tens ? digits.indexOf(tens) : 1) * 10 + digits.indexOf(ones);
}

function clockTime(hour: string, minute = "00", period = "") {
  let value = hourNumber(hour);
  if (/^(?:pm|下午|晚上|傍晚)$/i.test(period) && value < 12) value += 12;
  if (period === "中午" && value < 6) value += 12;
  if (/^(?:am|上午|凌晨|早上)$/i.test(period) && value === 12) value = 0;
  if (/^[ap]m$/i.test(period) && (Number(hour) > 12 || Number(hour) < 1)) return "invalid";
  return `${String(value).padStart(2, "0")}:${minute === "半" ? "30" : minute.padStart(2, "0")}`;
}

/** "每3天" 3, "隔天" and "every other day" 2, "每两周" 14. */
function intervalDays([text, amount, unit]: RegExpExecArray): number {
  if (/^隔/.test(text)) return amount ? 2 : 14;
  const count = /^other$/i.test(amount!) ? 2 : hourNumber(amount!);
  // "每隔一天" leaves one day out; with larger numbers people mean the same as "每三天".
  const spaced = text.startsWith("每隔") && count === 1 ? 2 : count;
  return /周|星期|week/i.test(unit!) ? spaced * 7 : spaced;
}

function recognize(text: string) {
  const links: string[] = [];
  let title = text.replace(/https?:\/\/[^\s<>"“”，。；！？、（）]+/gi, (raw) => {
    let link = raw.replace(/[.,;!?]+$/, "");
    if (link.endsWith(")") && !link.includes("(")) link = link.slice(0, -1);
    if (!URL.canParse(link)) return raw;
    links.push(link);
    return " ";
  });
  /** The exact text each recognised part came from, so a chip can take it back out of the input. */
  const spans: string[] = [];
  function take(pattern: RegExp) {
    const match = pattern.exec(title);
    if (match) {
      title = `${title.slice(0, match.index)} ${title.slice(match.index + match[0].length)}`;
      spans.push(match[0].trim());
    }
    return match;
  }
  const spanOf = (match: RegExpExecArray | null | undefined | false) => (match ? match[0].trim() : "");

  const project = take(/(?:^|[\s,，])[#＃]([\p{L}_][\p{L}\p{M}\d_-]*)/u);
  const priority = take(/(?:^|[\s,，])[!！](高|中|低|high\b|medium\b|low\b|urgent\b)/i);
  const estimate = take(/(?:预计|预估|估计|耗时|\best(?:imate[ds]?)?\.?|~)\s*[:：]?\s*(\d+(?:\.\d+)?|半)\s*(分钟|小时|钟头|hours?\b|hrs?\b|h\b|minutes?\b|mins?\b|m\b)/i);
  const relative = take(/(\d+(?:\.\d+)?|半)\s*(分钟|小时|钟头)之?后/i)
    ?? take(/\bin\s+(\d+(?:\.\d+)?)\s*(hours?|hrs?|h|minutes?|mins?|m)\b/i)
    ?? take(/\b(\d+(?:\.\d+)?)\s*(hours?|hrs?|h|minutes?|mins?|m)\s+from now\b/i);
  const monthly = take(/每(?:个)?月(?:的)?\s*(?:(\d{1,2})\s*[号日]|(最后一天|月底|底)|(初))/)
    ?? take(/\b(?:every month|monthly)\s+on\s+the\s+(?:(\d{1,2})(?:st|nd|rd|th)?|(last day))\b/i);
  const yearly = take(/每年(?:的)?\s*(\d{1,2})\s*月\s*(\d{1,2})\s*[号日]/)
    ?? take(/\b(?:every year|yearly)\s+on\s+(jan|feb|mar|apr|may|jun|jul|aug|sep|oct|nov|dec)[a-z]*\.?\s+(\d{1,2})(?:st|nd|rd|th)?\b/i);
  const workday = take(/每(?:个)?工作日|工作日(?:每天|都)|\bevery workday\b/i);
  const interval = take(/每隔?\s*(\d{1,3}|[一两二三四五六七八九十]{1,3})\s*(天|日|周|个?星期)(?!后)/)
    ?? take(/(隔天)|(隔周)/) ?? take(/\bevery\s+(\d{1,3}|other)\s+(days?|weeks?)\b/i);
  const weekly = take(/(每|下|本)?(?:周|星期)([一二三四五六日天])/)
    ?? take(/\b(?:(every|next|on)\s+)?(monday|tuesday|wednesday|thursday|friday|saturday|sunday)\b/i);
  const daily = take(/每天|每日|\b(?:every day|daily)\b/i);
  const day = take(/(?:\b(by|before|due|on)\s+)?(今天|明天|后天|\b(?:day after tomorrow|tomorrow|today)\b(?!['’]s)|\b\d{4}-\d{2}-\d{2}\b)/i);
  const endOfWork = take(/下班(?:之?前)?|\b(?:(?:by|before)\s+)?(?:eod|cob|end of (?:the )?(?:workday|day)|close of business)\b/i);
  const english = take(/\b(?:(at|by|before)\s+)?(\d{1,2})(?::(\d{2}))?\s*([ap]m)\b/i)
    ?? take(/\b(at|by|before)\s+(\d{1,2})(?::(\d{2}))?\b/i);
  const chinese = english ? null : take(/(?<!\d)(?!(?<=[\u4e00-\u9fff])一[点时])(?:(凌晨|早上|上午|中午|下午|傍晚|晚上)\s*)?(\d{1,2}|[一二]?十[一二三四五六七八九]?|[零一二两三四五六七八九])\s*(?:[点時时](?:钟)?(?:(半|\d{1,2})分?)?|[:：](\d{2})(?!\d))\s*(之?前)?/);
  const due = endOfWork || chinese?.[5] || /^(?:by|before|due)$/i.test(day?.[1] ?? "") || /^(?:by|before)$/i.test(english?.[1] ?? "")
    || ((day || chinese || weekly) && take(/截止(?:到)?|\b(?:due|by|before)\s*$/i));
  const reminder = take(/提醒我|\bremind me(?:\s+to)?\b/i);
  const time = endOfWork ? "18:00" : chinese ? clockTime(chinese[2]!, chinese[3] ?? chinese[4], chinese[1])
    : english ? clockTime(english[2]!, english[3], english[4]) : "";
  title = title.trim().replace(/^[,，:：]+\s*|\s*[,，:：]+$/g, "").replace(/\s+/g, " ");
  if (reminder) title = title.replace(/^to\s+/i, "");
  const dueWord = typeof due === "object" && due ? spanOf(due) : "";
  return {
    tokens: {
      project: spanOf(project), priority: spanOf(priority), estimate: spanOf(estimate), reminder: spanOf(reminder),
      when: [relative, monthly, yearly, workday, interval, weekly, daily, day, endOfWork, english, chinese].map(spanOf).filter(Boolean).concat(dueWord ? [dueWord] : []),
    },
    recognized: !!(links.length || project || priority || estimate || relative || monthly || yearly || workday || interval || weekly || daily || day || time || reminder),
    title: title || (links.length ? new URL(links[0]!).hostname : ""),
    notes: links.join("\n"), project: project?.[1] ?? "",
    priority: priorities[priority?.[1]?.toLowerCase() ?? ""] ?? "none",
    estimate: estimate ? String(minutes(estimate[1]!, estimate[2]!)) : "",
    after: relative ? minutes(relative[1]!, relative[2]!) : undefined,
    week: weekly?.[1]?.toLowerCase(), weekday: weekly?.[2]?.toLowerCase(),
    monthly: monthly ? { day: Number(monthly[1]) || (monthly[3] ? 1 : 31) } : undefined,
    yearly: yearly ? { month: months.indexOf(yearly[1]!.toLowerCase()) + 1 || Number(yearly[1]), day: Number(yearly[2]) } : undefined,
    workday: !!workday, every: interval ? intervalDays(interval) : undefined,
    daily: !!daily, day: day?.[2]?.toLowerCase(), due: !!due, reminder: !!reminder, time,
  };
}

export interface CaptureChip {
  key: "when" | "remind" | "priority" | "project" | "estimate";
  label: string;
  /** Text to remove from the input to drop this part (empty: nothing of its own to remove). */
  tokens: string[];
}

/**
 * What a one-line quick-add will be read as, one chip per recognised part, while typing. A chip's
 * tokens are the words it came from; removing them from the input undoes that part.
 */
export function captureChips(text: string, clock: CaptureClock, language: string, today: string): CaptureChip[] {
  const value = text.trim();
  if (!value || /[\r\n]/.test(value)) return [];
  const parsed = recognize(value);
  if (!parsed.recognized) return [];
  const draft = parseCapture(value, clock);
  const en = language === "en";
  const chips: CaptureChip[] = [];
  if (parsed.tokens.when.length) {
    const day = dayLabel(draft.date, language, today);
    const rule = captureRule(draft);
    const when = rule ? ruleLabel(rule, language) : `${draft.kind === "due" ? (en ? "Due " : "截止 ") : ""}${day}`;
    chips.push({ key: "when", label: `${when} ${draft.time.slice(0, 5)}`.trim(), tokens: parsed.tokens.when });
  }
  if (draft.remind) chips.push({ key: "remind", label: en ? "Remind" : "提醒", tokens: parsed.tokens.reminder ? [parsed.tokens.reminder] : [] });
  if (draft.priority !== "none") chips.push({
    key: "priority",
    label: ({ high: en ? "Urgent" : "紧急", medium: en ? "Important" : "重要", low: en ? "Low" : "低" } as const)[draft.priority],
    tokens: [parsed.tokens.priority],
  });
  if (draft.project) chips.push({ key: "project", label: `#${draft.project}`, tokens: [parsed.tokens.project] });
  if (draft.estimate) chips.push({ key: "estimate", label: en ? `~${draft.estimate} min` : `约 ${draft.estimate} 分钟`, tokens: [parsed.tokens.estimate] });
  return chips;
}

/** The input without a chip's words (and the doubled spaces they leave). */
export function withoutChip(text: string, chip: CaptureChip): string {
  let next = text;
  for (const token of chip.tokens) if (token) next = next.replace(token, " ");
  return next.replace(/\s{2,}/g, " ").trim();
}

export function isSmartCapture(text: string): boolean {
  const value = text.trim();
  return /[\r\n]/.test(value) || recognize(value).recognized;
}

export function parseCapture(text: string, { now, timezone }: CaptureClock): CaptureDraft {
  const parsed = recognize(text);
  const current = DateTime.fromISO(now, { zone: timezone });
  const { title, project, priority, estimate, notes, weekday, day, week } = parsed;
  const kind = parsed.monthly ? "monthly" : parsed.yearly ? "yearly" : parsed.workday ? "workday"
    : parsed.every && parsed.every > 1 ? "interval"
    : week === "每" || week === "every" ? "weekly" : parsed.daily || parsed.every === 1 ? "daily" : parsed.due ? "due" : "plan";
  let date = current.toISODate()!;
  let time = parsed.time;
  let relativeInstant: string | undefined;
  if (parsed.after !== undefined) {
    const target = Number.isFinite(parsed.after) ? current.plus({ minutes: parsed.after }) : null;
    date = target?.toISODate() ?? date;
    time = target?.isValid ? target.toFormat("HH:mm:ss") : "invalid";
    relativeInstant = target?.toUTC().toISO() ?? undefined;
  } else if (day) {
    const offset = day === "明天" || day === "tomorrow" ? 1 : day === "后天" || day === "day after tomorrow" ? 2 : 0;
    date = /^\d/.test(day) ? day : current.plus({ days: offset }).toISODate()!;
  } else {
    const passed = time && time <= current.toFormat("HH:mm");
    let days = passed && kind !== "due" ? 1 : 0;
    if (weekday) {
      const target = weekdays.indexOf(weekday) + 1 || "一二三四五六日".indexOf(weekday.replace("天", "日")) + 1;
      days = target - current.weekday;
      if (week === "下" || (week !== "本" && (days < 0 || (days === 0 && (passed || week === "next"))))) days += 7;
    }
    date = current.plus({ days }).toISODate()!;
    // Rules that name their own day start on the next one it falls on.
    const rule: RecurrenceRule | null = parsed.monthly ? { kind: "monthly", ...parsed.monthly } : parsed.yearly ? { kind: "yearly", ...parsed.yearly }
      : parsed.workday ? { kind: "workday" } : null;
    if (rule) date = nextOccurrence(rule, date, date) ?? "invalid";
  }
  return { title, project, priority, estimate, notes, kind, date, time, timezone, relativeInstant,
    ...(kind === "interval" ? { every: parsed.every } : {}), ...(parsed.monthly?.day === 31 ? { monthEnd: true } : {}),
    remind: parsed.reminder || (!!time && kind !== "due") };
}

function localTarget(draft: CaptureDraft) {
  const { date, time, timezone, relativeInstant } = draft;
  if (relativeInstant) {
    const exact = DateTime.fromISO(relativeInstant, { zone: timezone });
    if (exact.toISODate() === date && exact.toFormat("HH:mm:ss") === time) return exact;
  }
  const [hour, minute, second = 0] = time.split(":").map(Number);
  return DateTime.fromISO(date, { zone: timezone }).set({ hour, minute, second });
}

export function captureProblem(draft: CaptureDraft, language: string): string | null {
  const en = language === "en";
  if (!draft.title.trim()) return en ? "Enter a task title." : "请输入任务标题";
  if (draft.title.trim().length > 500 || draft.project.trim().length > 100 || draft.notes.length > 4000)
    return en ? "Shorten the title (500), project (100) or notes (4,000)." : "标题、项目和备注分别最多 500、100 和 4000 字";
  if (draft.estimate && (!/^\d+$/.test(draft.estimate) || Number(draft.estimate) > 43200))
    return en ? "Estimate must be 0–43,200 whole minutes." : "预计耗时须为 0–43200 之间的整数分钟";
  if (draft.remind && !draft.time) return en ? "Pick a reminder time." : "请选择提醒时间";
  if (!draft.date && (draft.time || draft.kind !== "plan")) return en ? "Pick a date." : "请选择日期";
  if (draft.date && !DateTime.fromISO(draft.date, { zone: draft.timezone }).isValid)
    return en ? "Check the date and time zone." : "请检查日期和时区";
  if (draft.time && (!/^([01]\d|2[0-3]):[0-5]\d(?::[0-5]\d)?$/.test(draft.time)
    || !localTarget(draft).toFormat("HH:mm:ss").startsWith(draft.time)))
    return en ? "Pick a valid time in this time zone." : "请选择该时区内有效的时间";
  return null;
}

export function capturePayload(draft: CaptureDraft): CreateTaskInput {
  const { title, notes, project, priority, estimate, timezone, kind, date, time, remind } = draft;
  const common = { title, notes: notes.trim() || null, project: project.trim() || null, priority, timezone,
    estimateMinutes: estimate === "" ? null : Number(estimate) };
  const repeat = captureRule(draft);
  if (repeat) {
    return CreateTaskInput.parse({ ...common, startDate: date, repeat,
      scheduledTime: time.slice(0, 5) || undefined, reminderTime: remind ? time.slice(0, 5) : undefined });
  }
  const instant = time ? localTarget(draft).toUTC().toISO() : null;
  const schedule = kind === "due" ? { dueDate: instant ? null : date, dueAt: instant }
    : { scheduledDate: instant ? null : date || null, scheduledAt: instant };
  return CreateTaskInput.parse({ ...common, ...schedule, reminderAt: remind ? instant : null });
}
