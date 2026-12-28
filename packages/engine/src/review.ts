import type { TaskStatus, WeekReview } from "@todocue/shared";
import type { TaskEngine } from "./engine.js";
import { addDays, assertDate, localDateOf, startOfLocalDay, weekdayOf } from "./time.js";

const PROJECTS = 6;
const DONE = 200;
const DEFERRED = 5;
const minutes = (ms: number): number => Math.round(ms / 60_000);

/** Adds focused time to the local day it ended on; `taskId` is null for focus without a task. */
export function logFocus(engine: TaskEngine, taskId: string | null, ms: number, endedAt: number): void {
  const spent = Math.max(0, Math.round(ms));
  if (!spent) return;
  engine.statement(`INSERT INTO focus_days (day, task_id, ms) VALUES (?, ?, ?)
    ON CONFLICT(day, task_id) DO UPDATE SET ms = ms + excluded.ms`).run(localDateOf(new Date(endedAt), engine.timezone), taskId ?? "", spent);
}

/** The week around `date` (today by default). */
export function weekReview(engine: TaskEngine, date: string = engine.today()): WeekReview {
  assertDate(date, "date");
  const zone = engine.timezone;
  const today = engine.today();
  const from = addDays(date, 1 - weekdayOf(date));
  const to = addDays(from, 6);
  const range = (first: string, last: string) => [startOfLocalDay(first, zone), startOfLocalDay(addDays(last, 1), zone)];
  const between = <T>(sql: string, first: string, last: string) => engine.statement(sql).all(...range(first, last)) as T[];

  type Done = { id: string; title: string; project: string | null; completed_at: string };
  const done = between<Done>(`SELECT id, title, project, completed_at FROM tasks
    WHERE status = 'done' AND completed_at >= ? AND completed_at < ? ORDER BY completed_at, id`, from, to);
  type Focus = { day: string; project: string | null; ms: number };
  const focus = engine.statement(`SELECT day, project, ms FROM focus_days LEFT JOIN tasks ON tasks.id = focus_days.task_id
    WHERE day BETWEEN ? AND ?`).all(from, to) as Focus[];

  const days = Array.from({ length: 7 }, (_, offset) => ({ date: addDays(from, offset), completed: 0, ms: 0 }));
  const projects = new Map<string | null, { completed: number; ms: number }>();
  const project = (name: string | null) => {
    const entry = projects.get(name) ?? { completed: 0, ms: 0 };
    projects.set(name, entry);
    return entry;
  };
  for (const task of done) {
    const day = days.find((entry) => entry.date === localDateOf(task.completed_at, zone));
    if (day) day.completed++;
    project(task.project).completed++;
  }
  for (const row of focus) {
    days.find((entry) => entry.date === row.day)!.ms += row.ms;
    project(row.project).ms += row.ms;
  }

  const running = today >= from && today <= to;
  const before = addDays(from, -7);
  const beforeTo = running ? addDays(today, -7) : addDays(from, -1);
  const [previousDone] = between<{ n: number }>("SELECT count(*) AS n FROM tasks WHERE status = 'done' AND completed_at >= ? AND completed_at < ?", before, beforeTo);
  const previousFocus = engine.statement("SELECT coalesce(sum(ms), 0) AS ms FROM focus_days WHERE day BETWEEN ? AND ?").get(before, beforeTo) as { ms: number };
  // Instances of a repeating task are made ahead of time; only what someone wrote down counts.
  const [created] = between<{ n: number }>("SELECT count(*) AS n FROM tasks WHERE series_id IS NULL AND created_at >= ? AND created_at < ?", from, to);
  const deferred = between<{ id: string; title: string; status: TaskStatus; count: number; total: number }>(`SELECT tasks.id, title, status, count(*) AS count, planner_deferrals AS total
    FROM task_deferrals JOIN tasks ON tasks.id = task_deferrals.task_id JOIN task_stats ON task_stats.task_id = tasks.id
    WHERE at >= ? AND at < ? GROUP BY tasks.id ORDER BY count DESC, total DESC, tasks.id LIMIT ${DEFERRED}`, from, to);

  return {
    from, to, today, timezone: zone,
    days: days.map(({ ms, ...day }) => ({ ...day, focusMinutes: minutes(ms) })),
    completed: done.length,
    created: created!.n,
    focusMinutes: minutes(focus.reduce((sum, row) => sum + row.ms, 0)),
    previous: { completed: previousDone!.n, focusMinutes: minutes(previousFocus.ms) },
    projects: [...projects].map(([name, { completed, ms }]) => ({ project: name, completed, focusMinutes: minutes(ms) }))
      .sort((a, b) => b.completed - a.completed || b.focusMinutes - a.focusMinutes || ((a.project ?? "") < (b.project ?? "") ? -1 : 1))
      .slice(0, PROJECTS),
    done: done.slice(0, DONE).map(({ completed_at, ...task }) => ({ ...task, completedAt: completed_at })),
    deferred,
  };
}
