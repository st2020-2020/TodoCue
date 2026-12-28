import { occursOn, type Task, type UpdateTaskInput, type Series } from "@todocue/shared";
import type { UndoAction } from "./toast.js";
import { DateTime, Info } from "luxon";

// Match CalendarRange: Chinese starts Monday; English follows the user's region.
// Keep ISO weekdays (Monday = 1) separate from JavaScript's Sunday = 0.
export function calendarFirstWeekday(language: string, region: string): number {
  return language === "en" ? Info.getStartOfWeek({ locale: region }) : 1;
}
export function calendarDays(span: "month" | "week", anchor: string, firstDay: number): string[] {
  const start = span === "month" ? `${anchor.slice(0, 7)}-01` : anchor;
  const weekday = new Date(`${start}T12:00:00Z`).getUTCDay() || 7;
  const offset = (weekday - firstDay + 7) % 7;
  const length = span === "week" ? 7 : Math.ceil((offset + DateTime.fromISO(start).daysInMonth!) / 7) * 7;
  return Array.from({ length }, (_, index) => shiftDate(start, index - offset));
}
export function weekdayLabels(language: string, firstDay = 1, full = false): string[] {
  const labels = language === "en"
    ? (full ? ["Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday", "Sunday"] : ["Mo", "Tu", "We", "Th", "Fr", "Sa", "Su"])
    : (full ? ["星期一", "星期二", "星期三", "星期四", "星期五", "星期六", "星期日"] : ["一", "二", "三", "四", "五", "六", "日"]);
  return Array.from({ length: 7 }, (_, index) => labels[(index + firstDay - 1) % 7]!);
}
export function calendarTitle(span: "month" | "week", anchor: string, language: string, firstDay: number, today: string): string {
  const date = (day: string) => new Date(`${day}T12:00:00Z`);
  if (span === "month") return new Intl.DateTimeFormat(language, { year: "numeric", month: "short", timeZone: "UTC" }).format(date(anchor));
  const days = calendarDays("week", anchor, firstDay);
  const year = days.every(day => day.slice(0, 4) === today.slice(0, 4)) ? undefined : "numeric";
  const formatter = new Intl.DateTimeFormat(language, { year, month: "short", day: "numeric", timeZone: "UTC" });
  // "12月21日 – 27日", "Dec 21 – 27": naming the same month twice does not fit beside the arrows.
  const last = !year && days[0]!.slice(0, 7) === days[6]!.slice(0, 7)
    ? `${Number(days[6]!.slice(-2))}${language === "en" ? "" : "日"}` : formatter.format(date(days[6]!));
  return `${formatter.format(date(days[0]!))} – ${last}`;
}
/** Making a formatter costs far more than using one, and a calendar page asks for hundreds of days. */
const dayFormats = new Map<string, Intl.DateTimeFormat>();
function dayFormat(timezone: string): Intl.DateTimeFormat {
  let format = dayFormats.get(timezone);
  if (!format) {
    format = new Intl.DateTimeFormat("en-CA", { timeZone: timezone, year: "numeric", month: "2-digit", day: "2-digit" });
    dayFormats.set(timezone, format);
  }
  return format;
}
export function dateOf(instant: string, timezone: string): string {
  const parts = dayFormat(timezone).formatToParts(new Date(instant));
  const value = (type: string) =>
    parts.find((part) => part.type === type)?.value;
  return `${value("year")}-${value("month")}-${value("day")}`;
}
export function planDate(task: Task): string | null {
  return (
    task.scheduledDate ??
    (task.scheduledAt ? dateOf(task.scheduledAt, task.timezone) : null) ??
    task.dueDate ??
    (task.dueAt ? dateOf(task.dueAt, task.timezone) : null)
  );
}
export interface DayTasks { planned: Task[]; history: Task[]; deadlines: Task[] }
/** What each day holds, worked out once for the whole page; order is kept. */
export function calendarIndex(tasks: Task[]): Map<string, DayTasks> {
  const days = new Map<string, DayTasks>();
  const at = (day: string) => {
    let found = days.get(day);
    if (!found) days.set(day, found = { planned: [], history: [], deadlines: [] });
    return found;
  };
  for (const task of tasks) {
    const plan = planDate(task);
    if (plan) at(plan)[task.status === "todo" ? "planned" : "history"].push(task);
    const due = task.status === "todo" ? task.dueDate ?? (task.dueAt ? dateOf(task.dueAt, task.timezone) : null) : null;
    if (due && due !== plan) at(due).deadlines.push(task);
  }
  return days;
}
export function calendarBucket(tasks: Task[], day: string): DayTasks {
  return calendarIndex(tasks).get(day) ?? { planned: [], history: [], deadlines: [] };
}
/** How full a day looks on the month grid, 0 to 5: five open tasks and fifty are both "full". */
export function dayFill(open: number): number {
  return Math.min(5, open);
}
export function shiftDate(date: string, days: number): string {
  const value = new Date(`${date}T12:00:00Z`);
  value.setUTCDate(value.getUTCDate() + days);
  return value.toISOString().slice(0, 10);
}
export function stepCalendar(state: { span: "month" | "week"; anchor: string; selected: string }, steps: number, firstDay: number) {
  if (state.span === "week") {
    const anchor = shiftDate(state.anchor, steps * 7);
    const weekday = new Date(`${state.selected}T12:00:00Z`).getUTCDay();
    const selected = calendarDays("week", anchor, firstDay).find(day => new Date(`${day}T12:00:00Z`).getUTCDay() === weekday)!;
    return { anchor, selected };
  }
  const month = new Date(`${state.anchor.slice(0, 7)}-01T12:00:00Z`);
  month.setUTCMonth(month.getUTCMonth() + steps);
  const last = new Date(Date.UTC(month.getUTCFullYear(), month.getUTCMonth() + 1, 0)).getUTCDate();
  month.setUTCDate(Math.min(Number(state.anchor.slice(-2)), last));
  const anchor = month.toISOString().slice(0, 10);
  return { anchor, selected: anchor };
}
export function taskOverdue(task: Task, today: string, now = Date.now()): boolean {
  return task.status === "todo" && (task.dueAt
    ? Date.parse(task.dueAt) < now
    : !!task.dueDate && task.dueDate < today);
}
/** Local calendar date of the machine, "YYYY-MM-DD". */
export function localToday(now = new Date()): string {
  return `${now.getFullYear()}-${String(now.getMonth() + 1).padStart(2, "0")}-${String(now.getDate()).padStart(2, "0")}`;
}
const DATE_PATTERN = /^\d{4}-\d{2}-\d{2}$/;
/**
 * Relative wording near today, otherwise "MMM d EEE" (zh: 10月19日周一, en: Mon, Oct 19), with the
 * year whenever it is not the current one — the same rule as the native client's `TCDate.dateLabel`.
 */
export function dayLabel(date: string, language: string, today: string = localToday()) {
  const en = language === "en";
  if (!date) return en ? "Unscheduled" : "未安排";
  if (date === today) return en ? "Today" : "今天";
  if (DATE_PATTERN.test(today)) {
    if (date === shiftDate(today, 1)) return en ? "Tomorrow" : "明天";
    if (date === shiftDate(today, -1)) return en ? "Yesterday" : "昨天";
  }
  const value = new Date(`${date}T12:00:00Z`);
  if (!DATE_PATTERN.test(date) || Number.isNaN(value.getTime())) return date;
  return new Intl.DateTimeFormat(language, {
    year: date.slice(0, 4) === today.slice(0, 4) ? undefined : "numeric",
    month: "short",
    day: "numeric",
    weekday: "short",
    timeZone: "UTC",
  }).format(value);
}
/** Hour cycle follows the system region, not the UI language: zh/en choose words, the OS chooses 12/24h. */
export function systemHour12(region: string | undefined = globalThis.navigator?.language): boolean {
  try {
    return new Intl.DateTimeFormat(region, { hour: "numeric" }).resolvedOptions().hour12 === true;
  } catch {
    return false;
  }
}
export function clockTime(instant: string, timezone: string, language: string, hour12 = systemHour12()): string {
  return new Intl.DateTimeFormat(language, {
    timeZone: timezone,
    hour: hour12 ? "numeric" : "2-digit",
    minute: "2-digit",
    hour12,
  }).format(new Date(instant));
}
/**
 * Label for an instant: today shows only the time, tomorrow "明天 HH:mm", anything else the
 * month and day (and year when not this one) before the time.
 */
export function instantLabel(instant: string, timezone: string, language: string, today: string = localToday(), hour12?: boolean): string {
  const en = language === "en";
  const time = clockTime(instant, timezone, language, hour12);
  const day = dateOf(instant, timezone);
  if (day === today) return time;
  if (DATE_PATTERN.test(today) && day === shiftDate(today, 1)) return `${en ? "Tomorrow" : "明天"} ${time}`;
  const label = new Intl.DateTimeFormat(language, {
    year: day.slice(0, 4) === today.slice(0, 4) ? undefined : "numeric",
    month: "short",
    day: "numeric",
    timeZone: "UTC",
  }).format(new Date(`${day}T12:00:00Z`));
  return `${label} ${time}`;
}
/**
 * A task's zone the way people say it ("北美太平洋时间 · GMT-8", "Pacific Time · GMT-8"), or null when
 * it is the zone this computer is already in. Falls back to the IANA id if the platform cannot name it.
 */
export function zoneLabel(timezone: string, language: string, at: Date = new Date(), local?: string): string | null {
  const here = local ?? Intl.DateTimeFormat().resolvedOptions().timeZone;
  if (timezone === here) return null;
  try {
    const part = (style: "longGeneric" | "shortOffset") => new Intl.DateTimeFormat(language, { timeZone: timezone, timeZoneName: style })
      .formatToParts(at).find((item) => item.type === "timeZoneName")?.value;
    const name = part("longGeneric"), offset = part("shortOffset");
    return name && offset ? `${name} · ${offset}` : timezone;
  } catch {
    return timezone;
  }
}
/** "每日" / "每周 一、三" / "每月 5 日" — the rule itself, without its time. */
export function ruleLabel(rule: Series["rule"], language: string): string {
  const en = language === "en";
  switch (rule.kind) {
    case "daily": return en ? "Daily" : "每日";
    case "workday": return en ? "Workdays (China)" : "工作日";
    case "interval": return en ? `Every ${rule.days} days` : `每 ${rule.days} 天`;
    case "monthly":
      if (rule.day === 31) return en ? "Last day of the month" : "每月最后一天";
      return en ? `Monthly on day ${rule.day}` : `每月 ${rule.day} 日`;
    case "yearly": {
      const date = new Date(Date.UTC(2024, rule.month - 1, rule.day));
      return en ? `Yearly on ${new Intl.DateTimeFormat("en", { timeZone: "UTC", month: "short", day: "numeric" }).format(date)}`
        : `每年 ${rule.month} 月 ${rule.day} 日`;
    }
  }
  const names = en ? ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"] : weekdayLabels(language, 1, false);
  const days = [...rule.weekdays].sort((a, b) => a - b).map((day) => names[day - 1]).filter(Boolean);
  return `${en ? "Weekly" : "每周"} ${days.join(en ? ", " : "、")}`;
}
export type RescheduleMode = "plan" | "reminder" | "all";

function checkedDay(date: string, zone: string): string {
  if (!DATE_PATTERN.test(date) || DateTime.fromISO(date, { zone }).toISODate() !== date)
    throw new Error("Invalid planned date or timezone");
  return date;
}

function moveInstant(value: string, date: string, zone: string) {
  const original = DateTime.fromISO(value, { zone });
  if (!original.isValid) throw new Error("Invalid task time");
  if (original.toISODate() === date) return { instant: value, adjusted: false };
  const clock = original.toFormat("HH:mm:ss.SSS");
  const moved = DateTime.fromISO(`${date}T${clock}`, { zone });
  if (!moved.isValid || moved.toISODate() !== date) throw new Error("Invalid local date");
  const offsets = moved.getPossibleOffsets();
  const first = offsets.reduce((earliest, candidate) => candidate < earliest ? candidate : earliest);
  return {
    instant: first.toUTC().toISO()!,
    adjusted: offsets.length > 1 || first.toFormat("HH:mm:ss.SSS") !== clock,
  };
}

export function previewReschedule(task: Task, date: string, mode: RescheduleMode, now = Date.now()) {
  const zone = task.timezone;
  checkedDay(date, zone);
  const dayOf = (value: string) => dateOf(value, zone);
  const anchor = planDate(task) ?? (task.reminderAt ? dayOf(task.reminderAt) : date);
  const days = DateTime.fromISO(date, { zone: "utc" }).diff(DateTime.fromISO(anchor, { zone: "utc" }), "days").days;
  let adjustedTime = false;
  let expiredReminder = false;
  const shiftInstant = (value: string) => {
    const moved = moveInstant(value, shiftDate(dayOf(value), days), zone);
    adjustedTime ||= moved.adjusted;
    return moved.instant;
  };
  const patch: UpdateTaskInput = {
    expectedVersion: task.version,
    scheduledDate: task.scheduledAt ? null : date,
    scheduledAt: task.scheduledAt ? shiftInstant(task.scheduledAt) : null,
  };
  if (days && mode !== "plan" && task.reminderAt) {
    const reminder = shiftInstant(task.reminderAt);
    expiredReminder = Date.parse(reminder) <= now;
    patch.reminderAt = expiredReminder ? null : reminder;
  }
  if (days && mode === "all" && (task.dueDate || task.dueAt)) {
    patch.dueAt = task.dueAt ? shiftInstant(task.dueAt) : null;
    patch.dueDate = task.dueDate ? checkedDay(shiftDate(task.dueDate, days), zone) : null;
  }
  if (patch.scheduledAt || patch.dueAt || patch.reminderAt) patch.timezone = zone;
  const dueAt = patch.dueAt === undefined ? task.dueAt : patch.dueAt;
  const dueDay = dueAt ? dayOf(dueAt) : patch.dueDate ?? task.dueDate;
  const afterDeadline = (day: string, instant?: string | null) => !!dueDay && (
    day > dueDay || (day === dueDay && !!instant && !!dueAt && Date.parse(instant) > Date.parse(dueAt))
  );
  const pastDeadline = afterDeadline(date, patch.scheduledAt);
  const reminderPastDeadline = !!patch.reminderAt && afterDeadline(dayOf(patch.reminderAt), patch.reminderAt);
  return { patch, pastDeadline, reminderPastDeadline, expiredReminder, adjustedTime };
}

export function reschedule(task: Task, date: string, mode: RescheduleMode = "plan", now = Date.now()): UpdateTaskInput {
  return previewReschedule(task, date, mode, now).patch;
}

export function rescheduleToTomorrow(task: Task, today: string, mode?: RescheduleMode): UpdateTaskInput {
  const tomorrow = shiftDate(checkedDay(today, "UTC"), 1);
  const patch = reschedule(task, tomorrow, mode);
  if (mode) return patch;
  const dueDay = task.dueDate ?? (task.dueAt ? dateOf(task.dueAt, task.timezone) : null);
  if (dueDay && dueDay < tomorrow) {
    patch.dueDate = task.dueAt ? null : tomorrow;
    patch.dueAt = task.dueAt ? moveInstant(task.dueAt, tomorrow, task.timezone).instant : null;
    if (patch.dueAt) patch.timezone = task.timezone;
  }
  return patch;
}

export function landsAfterDeadline(task: Task, date: string, mode: RescheduleMode = "plan"): boolean {
  return previewReschedule(task, date, mode).pastDeadline;
}
export function ghostDates(
  series: Series,
  from: string,
  to: string,
  existing: Set<string>,
): string[] {
  if (series.status !== "active" || !series.generatedThrough) return [];
  const output: string[] = [];
  let day = from > series.startDate ? from : series.startDate;
  if (day <= series.generatedThrough)
    day = shiftDate(series.generatedThrough, 1);
  for (
    let safety = 0;
    day <= to && (!series.endDate || day <= series.endDate) && safety < 3660;
    safety++, day = shiftDate(day, 1)
  ) {
    if (occursOn(series.rule, series.startDate, day) && !existing.has(`${series.id}:${day}`)) output.push(day);
  }
  return output;
}

export type RescheduleUndo = Extract<UndoAction, { kind: "reschedule" }>;

export function rescheduleUndo(before: Task, after: Task): RescheduleUndo {
  const dueMoved = before.dueDate !== after.dueDate || before.dueAt !== after.dueAt;
  return {
    kind: "reschedule",
    taskId: before.id,
    scheduledDate: before.scheduledDate,
    scheduledAt: before.scheduledAt,
    timezone: before.timezone,
    ...(dueMoved ? { dueDate: before.dueDate, dueAt: before.dueAt } : {}),
    ...(before.reminderAt !== after.reminderAt ? { reminderAt: before.reminderAt } : {}),
    expectedVersion: after.version,
  };
}

export function rescheduleUndoPatch(action: RescheduleUndo, now = Date.now()): UpdateTaskInput {
  const patch: UpdateTaskInput = {
    expectedVersion: action.expectedVersion,
    scheduledDate: action.scheduledDate,
    scheduledAt: action.scheduledAt,
  };
  if (action.dueDate !== undefined) {
    patch.dueDate = action.dueDate;
    patch.dueAt = action.dueAt;
  }
  if (action.reminderAt !== undefined)
    patch.reminderAt = action.reminderAt && Date.parse(action.reminderAt) > now ? action.reminderAt : null;
  if (patch.scheduledAt || patch.dueAt || patch.reminderAt) patch.timezone = action.timezone;
  return patch;
}
