import { TodoCueError, type ContextInfo, type RecurrenceRule } from "@todocue/shared";
import { addDays } from "@todocue/engine";

const WEEKDAYS: Record<string, number> = {
  mon: 1, monday: 1, "周一": 1, tue: 2, tuesday: 2, "周二": 2, wed: 3, wednesday: 3, "周三": 3,
  thu: 4, thursday: 4, "周四": 4, fri: 5, friday: 5, "周五": 5, sat: 6, saturday: 6, "周六": 6, sun: 7, sunday: 7, "周日": 7, "周天": 7,
};

export function parseWeekdays(v: string): number[] {
  return v
    .split(/[,\s]+/)
    .filter(Boolean)
    .map((w) => {
      if (/^[1-7]$/.test(w)) return Number(w);
      const d = WEEKDAYS[w.toLowerCase()];
      if (!d) throw TodoCueError.validation(`unknown weekday: ${w}`);
      return d;
    });
}

const REPEATS = ["daily", "weekly", "monthly", "yearly", "workday", "interval"];

/** The rule `--repeat` and its companions describe; null without `--repeat`. */
export function parseRepeat(opts: { repeat?: string; weekdays?: string; on?: string; every?: string }): RecurrenceRule | null {
  const kind = opts.repeat;
  if (kind !== undefined && !REPEATS.includes(kind)) {
    throw TodoCueError.validation(`--repeat must be one of ${REPEATS.join(", ")}`);
  }
  if (opts.weekdays !== undefined && kind !== "weekly") throw TodoCueError.validation("--weekdays requires --repeat weekly");
  if (opts.on !== undefined && kind !== "monthly" && kind !== "yearly") throw TodoCueError.validation("--on requires --repeat monthly or yearly");
  if (opts.every !== undefined && kind !== "interval") throw TodoCueError.validation("--every requires --repeat interval");
  if (kind === "weekly") return { kind, weekdays: parseWeekdays(opts.weekdays ?? "") };
  if (kind === "monthly") {
    if (!/^\d{1,2}$/.test(opts.on ?? "")) throw TodoCueError.validation("--repeat monthly needs --on <day>, 1 to 31");
    return { kind, day: Number(opts.on) };
  }
  if (kind === "yearly") {
    const on = /^(\d{1,2})-(\d{1,2})$/.exec(opts.on ?? "");
    if (!on) throw TodoCueError.validation("--repeat yearly needs --on <MM-DD>");
    return { kind, month: Number(on[1]), day: Number(on[2]) };
  }
  if (kind === "interval") {
    if (!/^\d{1,3}$/.test(opts.every ?? "")) throw TodoCueError.validation("--repeat interval needs --every <days>, 2 to 365");
    return { kind, days: Number(opts.every) };
  }
  return kind === undefined ? null : { kind } as RecurrenceRule;
}

/** Resolve `today`, `tomorrow`, `+Nd`, or YYYY-MM-DD. */
export function resolveDate(v: string, ctx: ContextInfo): string {
  const s = v.trim().toLowerCase();
  if (s === "today" || s === "今天") return ctx.today;
  if (s === "tomorrow" || s === "明天") return addDays(ctx.today, 1);
  if (s === "yesterday" || s === "昨天") return addDays(ctx.today, -1);
  const rel = /^\+(\d+)d$/.exec(s);
  if (rel) return addDays(ctx.today, Number.parseInt(rel[1]!, 10));
  if (/^\d{4}-\d{2}-\d{2}$/.test(s)) return s;
  throw TodoCueError.validation(`invalid date: ${v} (use YYYY-MM-DD, today, tomorrow, +Nd)`);
}

/**
 * Resolve an instant argument to a local ISO date-time (interpreted by the runtime
 * in its timezone) or pass through explicit ISO strings.
 * Forms: `HH:mm` (today), `tomorrow 09:00`, `YYYY-MM-DD HH:mm`, `+30m`, `+2h`, ISO.
 */
export function resolveInstant(v: string, ctx: ContextInfo): string {
  const s = v.trim();
  const rel = /^\+(\d+)\s*(m|min|h|d)$/i.exec(s);
  if (rel) {
    const n = Number.parseInt(rel[1]!, 10);
    const unit = rel[2]!.toLowerCase();
    const ms = unit.startsWith("m") ? n * 60_000 : unit === "h" ? n * 3600_000 : n * 86_400_000;
    return new Date(new Date(ctx.now).getTime() + ms).toISOString();
  }
  const timeOnly = /^([01]?\d|2[0-3]):([0-5]\d)$/.exec(s);
  if (timeOnly) return `${ctx.today}T${timeOnly[1]!.padStart(2, "0")}:${timeOnly[2]}:00`;
  const dayTime = /^(\S+)\s+([01]?\d|2[0-3]):([0-5]\d)$/.exec(s);
  if (dayTime) {
    const date = resolveDate(dayTime[1]!, ctx);
    return `${date}T${dayTime[2]!.padStart(2, "0")}:${dayTime[3]}:00`;
  }
  if (/^\d{4}-\d{2}-\d{2}T/.test(s)) return s;
  throw TodoCueError.validation(`invalid time: ${v} (use HH:mm, "tomorrow 09:00", "YYYY-MM-DD HH:mm", +30m, or ISO)`);
}
