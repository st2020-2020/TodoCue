import { DateTime } from "luxon";
import type { Task, UpdateTaskInput } from "@todocue/shared";
import { clockTime, dateOf, dayLabel, previewReschedule, shiftDate, taskOverdue } from "./dates.js";
import type { IconName } from "./icons.js";

/**
 * Putting a task off, as pure functions: which moments are offered, what each one writes, and what
 * to say afterwards. One press is the whole thing, so every choice has to do what people mean by it:
 *
 * - The reminder goes along. Put off to later today, a task also calls at that time: nothing else
 *   would bring it back.
 * - A deadline of today or earlier moves to the new day, and the toast says so. Left behind, the task
 *   would stay in today's list, as if nothing had happened, and be overdue tomorrow.
 * - A deadline on a later day is a promise and stays: the task is back in the list on that day. A
 *   choice beyond it says so before it is pressed.
 */

/** A day, and what happens to the clock time: kept when left out, removed with null. */
export interface PostponeTarget {
  date: string;
  time?: string | null;
  /** Call at `time`. Left out, a reminder the task already has just goes along. */
  remind?: boolean;
}

export type PostponeKey = "later" | "tonight" | "today" | "tomorrow" | "weekend" | "nextWeek";

export interface PostponeChoice {
  key: PostponeKey;
  label: string;
  icon: IconName;
  /** Exactly when that is, shown beside the label. */
  at: string;
  /** The deadline this would miss. */
  misses: string | null;
  target: PostponeTarget;
}

const EVENING = 20;

/** The Monday after `today` (a week from today when today is Monday). */
export function nextMonday(today: string): string {
  return shiftDate(today, ((8 - weekday(today)) % 7) || 7);
}
/** 0 is Sunday. */
const weekday = (date: string) => new Date(`${date}T12:00:00Z`).getUTCDay();

function instantOf(date: string, time: string, zone: string): string {
  const at = DateTime.fromISO(`${date}T${time}`, { zone });
  if (!at.isValid) throw new Error("Invalid task time");
  return at.toUTC().toISO()!;
}

/** "20:00" the way the computer writes times. */
export const wallTime = (time: string, language: string, hour12?: boolean) => clockTime(`2000-01-01T${time}:00Z`, "UTC", language, hour12);

const plannedDay = (task: Task) => task.scheduledDate ?? (task.scheduledAt ? dateOf(task.scheduledAt, task.timezone) : null);
const dueDay = (task: Task) => task.dueDate ?? (task.dueAt ? dateOf(task.dueAt, task.timezone) : null);

export function postponePatch(task: Task, target: PostponeTarget, today: string, now = Date.now()): UpdateTaskInput {
  const zone = task.timezone;
  const { patch } = previewReschedule(task, target.date, "reminder", now);
  if (target.time !== undefined) {
    const at = target.time ? instantOf(target.date, target.time, zone) : null;
    patch.scheduledAt = at;
    patch.scheduledDate = at ? null : target.date;
    if (target.remind !== undefined) patch.reminderAt = target.remind && at && Date.parse(at) > now ? at : null;
  }
  if (deadlineMoves(task, target, today, now)) {
    patch.dueDate = target.date;
    patch.dueAt = null;
  }
  if (patch.scheduledAt || patch.reminderAt) patch.timezone = zone;
  return patch;
}

/** No day any more. The task stays in "All"; only its plan and its reminder go. */
export function unplanPatch(task: Task): UpdateTaskInput {
  return { expectedVersion: task.version, scheduledDate: null, scheduledAt: null, ...(task.reminderAt ? { reminderAt: null } : {}) };
}

/** Overdue or due today: the deadline alone keeps the task in today's list. */
export function dueByToday(task: Task, today: string, now = Date.now()): boolean {
  const due = dueDay(task);
  return !!due && (due <= today || taskOverdue(task, today, now));
}
export function deadlineMoves(task: Task, target: PostponeTarget, today: string, now = Date.now()): boolean {
  return taskOverdue(task, today, now) || target.date > today && dueByToday(task, today, now);
}

/** The deadline that planning the task for `target` would miss, if it stays where it is. */
export function missedDeadline(task: Task, target: PostponeTarget, today: string, now = Date.now()): string | null {
  const due = dueDay(task);
  if (!due || deadlineMoves(task, target, today, now)) return null;
  if (target.date !== due) return target.date > due ? due : null;
  const time = target.time === undefined ? (task.scheduledAt ? DateTime.fromISO(task.scheduledAt, { zone: task.timezone }).toFormat("HH:mm") : null) : target.time;
  return task.dueAt && time && Date.parse(instantOf(target.date, time, task.timezone)) > Date.parse(task.dueAt) ? due : null;
}

/**
 * The moments worth offering right now, nearest first. Those that make no sense are left out: tonight
 * once it is evening, the weekend on a Friday (that is tomorrow), next Monday on a Sunday, and the
 * day the task is planned for already.
 */
export function postponeChoices(task: Task, today: string, language: string, now = Date.now(), hour12?: boolean): PostponeChoice[] {
  const en = language === "en";
  const zone = task.timezone;
  const local = DateTime.fromMillis(now, { zone });
  const planned = plannedDay(task);
  const here = dueByToday(task, today, now);
  const ahead = !!planned && planned > today && !here;
  const day = weekday(today);
  const own = task.scheduledAt ? ` ${clockTime(task.scheduledAt, zone, language, hour12)}` : "";
  const name = (date: string) => new Intl.DateTimeFormat(language, { weekday: "short", timeZone: "UTC" }).format(new Date(`${date}T12:00:00Z`));
  const month = (date: string) => new Intl.DateTimeFormat(language, { month: "short", day: "numeric", timeZone: "UTC" }).format(new Date(`${date}T12:00:00Z`));
  const choices: Omit<PostponeChoice, "misses">[] = [];
  if (ahead) choices.push({ key: "today", label: en ? "Today" : "今天", icon: "sun", at: `${name(today)}${own}`, target: { date: today } });
  else if (local.toISODate() === today) {
    // About two hours, on the half hour: a time people would have picked themselves.
    const soon = local.plus({ hours: 2 }).startOf("minute");
    const later = soon.plus({ minutes: (30 - (soon.minute % 30)) % 30 });
    const evening = local.set({ hour: EVENING, minute: 0, second: 0, millisecond: 0 });
    if (later.toISODate() === today && later.hour < 22 && +later !== +evening)
      choices.push({ key: "later", label: en ? "Later today" : "晚一点", icon: "clock", at: wallTime(later.toFormat("HH:mm"), language, hour12), target: { date: today, time: later.toFormat("HH:mm"), remind: true } });
    if (local.hour < EVENING - 1)
      choices.push({ key: "tonight", label: en ? "Tonight" : "今晚", icon: "moon", at: wallTime(`${EVENING}:00`, language, hour12), target: { date: today, time: `${EVENING}:00`, remind: true } });
  }
  const tomorrow = shiftDate(today, 1);
  const days: [PostponeKey, string, IconName, string, string][] = [["tomorrow", en ? "Tomorrow" : "明天", "tomorrow", tomorrow, name(tomorrow)]];
  if (day >= 1 && day <= 4) {
    const saturday = shiftDate(today, 6 - day);
    days.push(["weekend", en ? "Weekend" : "周末", "leaf", saturday, month(saturday)]);
  }
  if (day !== 0) days.push(["nextWeek", en ? "Next Monday" : "下周一", "calendar", nextMonday(today), month(nextMonday(today))]);
  for (const [key, label, icon, date, at] of days)
    if (date !== planned || here) choices.push({ key, label, icon, at: `${at}${own}`, target: { date } });
  return choices.map((choice) => ({ ...choice, misses: missedDeadline(task, choice.target, today, now) }));
}

/** What the toast says. Short: it shares one line with "Undo". */
/** From this many times on, saying so and offering another way helps more than another day. */
export const STUCK_AFTER = 3;
export function isStuck(task: Task): boolean {
  return task.status === "todo" && (task.deferrals ?? 0) >= STUCK_AFTER;
}

export function postponeMessage(task: Task, target: PostponeTarget, today: string, language: string, now = Date.now(), hour12?: boolean): string {
  const en = language === "en";
  const day = target.date === today && target.time && !en ? (Number(target.time.slice(0, 2)) >= 18 ? "今晚" : "今天") : dayLabel(target.date, language, today).replace(/^To/, "to"); // "Moved to tomorrow", but "Moved to Dec 28"
  const when = `${day}${target.time ? ` ${wallTime(target.time, language, hour12)}` : ""}`;
  if (target.date > today && deadlineMoves(task, target, today, now)) return en ? `Moved to ${when}, deadline too` : `已推迟到${when}，截止日顺延`;
  if (missedDeadline(task, target, today, now)) return en ? `Moved to ${when}, past the deadline` : `已推迟到${when}，晚于截止日`;
  if (target.remind) return en ? `Reminding you ${when}` : `${when} 再提醒你`;
  return en ? `Moved to ${when}` : `已推迟到${when}`;
}
