import type { RecurrenceRule } from "./schemas.js";
import holidays from "./holidays.json" with { type: "json" };

/**
 * When a repeating task happens. Dates are local calendar days (YYYY-MM-DD). The native runtime has
 * the same rules in `crates/todocue-core/src/recurrence.rs` and reads the same `holidays.json`.
 */

const DAY_MS = 86_400_000;
const dayNumber = (date: string): number => Date.parse(`${date}T00:00:00Z`) / DAY_MS;
const dateOf = (day: number): string => new Date(day * DAY_MS).toISOString().slice(0, 10);
const daysInMonth = (year: number, month: number): number => new Date(Date.UTC(year, month, 0)).getUTCDate();

/** Mainland China's public holidays and make-up workdays, as the State Council announces them each year. */
const years = holidays as Record<string, { off: string[]; work: string[] } | undefined>;

/** The last year whose holidays are known; later ones count Monday to Friday. */
export const HOLIDAYS_THROUGH = Math.max(...Object.keys(years).map(Number));

/** What the announcement says about this day: a public holiday, a make-up workday, or nothing. */
export function holidayMark(date: string): "off" | "work" | null {
  const year = years[date.slice(0, 4)];
  const day = date.slice(5);
  if (year?.work.includes(day)) return "work";
  return year?.off.some((range) => day >= range.slice(0, 5) && day <= range.slice(6)) ? "off" : null;
}

export function isWorkday(date: string): boolean {
  const mark = holidayMark(date);
  if (mark) return mark === "work";
  const weekday = new Date(`${date}T00:00:00Z`).getUTCDay();
  return weekday !== 0 && weekday !== 6;
}

/** `start` anchors rules that count days; a month without the wanted day uses its last one. */
export function occursOn(rule: RecurrenceRule, start: string, date: string): boolean {
  if (date < start) return false;
  const [year, month, day] = date.split("-").map(Number) as [number, number, number];
  switch (rule.kind) {
    case "daily":
      return true;
    case "weekly":
      return rule.weekdays.includes(new Date(`${date}T00:00:00Z`).getUTCDay() || 7);
    case "interval":
      return (dayNumber(date) - dayNumber(start)) % rule.days === 0;
    case "monthly":
      return day === Math.min(rule.day, daysInMonth(year, month));
    case "yearly":
      return month === rule.month && day === Math.min(rule.day, daysInMonth(year, month));
    case "workday":
      return isWorkday(date);
  }
}

/** The first occurrence on or after `from`; every rule has one within 366 days. */
export function nextOccurrence(rule: RecurrenceRule, start: string, from: string): string | null {
  const first = dayNumber(from > start ? from : start);
  for (let day = first; day <= first + 366; day++) {
    const date = dateOf(day);
    if (occursOn(rule, start, date)) return date;
  }
  return null;
}
