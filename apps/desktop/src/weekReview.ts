import type { WeekReview } from "@todocue/shared";
import { dateOf, shiftDate } from "./dates.js";

/** "25 分钟", "3 小时", "3 小时 20 分" */
export function span(minutes: number, language: string): string {
  const en = language === "en";
  const hours = Math.floor(minutes / 60), rest = minutes % 60;
  if (!hours) return en ? `${rest} min` : `${rest} 分钟`;
  if (!rest) return en ? `${hours} h` : `${hours} 小时`;
  return en ? `${hours} h ${rest} min` : `${hours} 小时 ${rest} 分`;
}

const short = (date: string, language: string, options: Intl.DateTimeFormatOptions) =>
  new Intl.DateTimeFormat(language, { timeZone: "UTC", ...options }).format(new Date(`${date}T12:00:00Z`));

/** "12月21日 – 27日", "Dec 28 – Jan 3" */
export function weekLabel(from: string, to: string, language: string): string {
  const day: Intl.DateTimeFormatOptions = { month: "short", day: "numeric" };
  if (from.slice(0, 7) !== to.slice(0, 7)) return `${short(from, language, day)} – ${short(to, language, day)}`;
  return `${short(from, language, day)} – ${language === "en" ? Number(to.slice(8)) : `${Number(to.slice(8))}日`}`;
}
export const weekdayName = (date: string, language: string, long = false) => short(date, language, { weekday: long ? "long" : language === "en" ? "short" : "narrow" });

/** How the week compares, in a few words; null when there is nothing to compare with. */
export function comparison(now: number, before: number, language: string, unit: (value: number) => string): string | null {
  if (!now && !before) return null;
  const en = language === "en";
  if (now === before) return en ? "same as last week" : "和上周同期一样";
  const difference = unit(Math.abs(now - before));
  if (en) return `${difference} ${now > before ? "more" : "less"} than last week`;
  return `比上周同期${now > before ? "多" : "少"} ${difference}`;
}

/** Bars in proportion to the tallest one; anything there at all stays visible. */
export function heights(values: number[]): number[] {
  const most = Math.max(...values, 0);
  return values.map((value) => (value > 0 ? Math.max(0.08, value / most) : 0));
}

/** What was finished, by day, the latest day first. */
export function byDay(review: WeekReview, only: string | null): { date: string; tasks: WeekReview["done"] }[] {
  const days = new Map<string, WeekReview["done"]>();
  for (const task of review.done) {
    const date = dateOf(task.completedAt, review.timezone);
    if (only && date !== only) continue;
    days.set(date, [...(days.get(date) ?? []), task]);
  }
  return [...days].map(([date, tasks]) => ({ date, tasks })).reverse();
}

export function neighbour(review: WeekReview, weeks: number): string {
  return shiftDate(review.from, weeks * 7);
}

/** The week as Markdown, for a weekly report. */
export function weeklyReport(review: WeekReview, language: string): string {
  const en = language === "en";
  // Titles are plain text: they must not turn into headings, links or lists.
  const plain = (text: string) => text.replace(/\s+/g, " ").replace(/([\\`*_[\]<>#])/g, "\\$1");
  const lines = [
    `# ${en ? "Week" : "周报"} ${review.from} – ${review.to}`, "",
    en ? `Finished ${review.completed} · added ${review.created} · focused ${span(review.focusMinutes, language)}`
      : `完成 ${review.completed} 件 · 新增 ${review.created} 件 · 专注 ${span(review.focusMinutes, language)}`,
  ];
  const groups = new Map<string, string[]>();
  for (const task of review.done) groups.set(task.project ?? "", [...(groups.get(task.project ?? "") ?? []), task.title]);
  if (groups.size) lines.push("", `## ${en ? "Done" : "完成"}`);
  for (const [project, titles] of [...groups].sort(([a], [b]) => Number(!a) - Number(!b))) {
    lines.push("", `### ${project ? plain(project) : en ? "Other" : "其他"}`, ...titles.map((title) => `- ${plain(title)}`));
  }
  const open = review.deferred.filter((task) => task.status === "todo");
  if (open.length) lines.push("", `## ${en ? "Put off" : "推迟的事"}`, ...open.map((task) =>
    `- ${plain(task.title)}${en ? ` (${task.total}×)` : `（共 ${task.total} 次）`}`));
  return `${lines.join("\n")}\n`;
}
