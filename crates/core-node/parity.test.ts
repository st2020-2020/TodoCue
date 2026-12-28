import { mkdtempSync, rmSync } from "node:fs";
import os from "node:os";
import path from "node:path";
import { expect, it } from "vitest";
import * as ts from "../../packages/engine/src/index.js";
import * as rust from "./bridge.js";

/** A repeatable stream of numbers, so a failure names a seed that reproduces it. */
const random = (seed: number) => () => ((seed = (seed * 1103515245 + 12345) & 0x7fffffff) >>> 8) / 0x7fffff;
const NOW = "2026-10-31T21:30:00.000Z"; // the evening before US clocks change

it("creates the same schema, object for object", () => {
  const shape = (db: any) => db.prepare("SELECT type, name, tbl_name FROM sqlite_schema WHERE name NOT LIKE 'sqlite_%' ORDER BY type, name").all();
  const columns = (db: any) => shape(db).filter((o: any) => o.type === "table").map((o: any) => [o.name, db.pragma(`table_info(${o.name})`)]);
  const [a, b] = [ts.openDatabase({ path: ":memory:" }).db, rust.openDatabase({ path: ":memory:" }).db];
  expect(shape(b)).toEqual(shape(a));
  expect(columns(b)).toEqual(columns(a));
});

it.each(Array.from({ length: 12 }, (_, i) => i + 1))("answers alike on the same database file (seed %i)", (seed) => {
  const next = random(seed * 7919), pick = <T,>(items: T[]) => items[Math.floor(next() * items.length)]!;
  const dir = mkdtempSync(path.join(os.tmpdir(), "todocue-parity-")), open: { close(): void }[] = [];
  try {
    const file = path.join(dir, "todocue.sqlite"), clock = new ts.FakeClock(NOW), timezone = pick(["Asia/Shanghai", "America/New_York", "Europe/London", "UTC"]);
    const writer = ts.openDatabase({ path: file });
    open.push(writer.db);
    const engine = new ts.TaskEngine({ db: writer.db, clock, timezone });
    const day = () => ts.addDays("2026-10-31", Math.floor(next() * 9) - 4), time = () => `${String(Math.floor(next() * 24)).padStart(2, "0")}:${pick(["00", "15", "30"])}`;
    for (let i = 0; i < 60; i++) {
      clock.advance(Math.floor(next() * 3) * 1000);
      const { task } = engine.createTask({ title: `Task ${i}`, project: pick([null, "家", "Work", "Zoo"]), priority: pick(["none", "low", "medium", "high"]), timezone: next() < 0.2 ? "America/New_York" : undefined,
        ...pick([{}, { scheduledDate: day() }, { scheduledAt: `${day()}T${time()}` }]), ...pick([{}, {}, { dueDate: day() }, { dueAt: `${day()}T${time()}` }]), ...(next() < 0.3 ? { reminderAt: `${day()}T${time()}` } : {}) });
      if (next() < 0.15) engine.completeTask(task.id);
      else if (next() < 0.08) engine.cancelTask(task.id);
    }
    engine.createSeries({ title: "Standup", rule: { kind: "weekly", weekdays: [1, 3, 5] }, scheduledTime: "01:30", reminderTime: "01:15" });
    engine.createSeries({ title: "Water", rule: { kind: "daily" } });
    for (const title of ["喝水", "Stretch", "Eyes"]) {
      const rule = engine.periodic.create({ title, intervalMinutes: pick([20, 45, 90]), windows: pick([[{ start: "09:00", end: "18:00" }], [{ start: "08:30", end: "12:00" }, { start: "13:15", end: "22:45" }]]),
        weekdays: pick([[1, 2, 3, 4, 5], [6, 7], [1, 2, 3, 4, 5, 6, 7]]), mode: pick(["after_completion", "fixed"] as const), followUpMinutes: pick([0, 5, 10]) } as any);
      if (next() < 0.3) engine.periodic.update(rule.id, { enabled: false, expectedVersion: rule.version } as any);
    }
    for (let i = 0; i < 4; i++) {
      const view = pick(["all", "upcoming"] as const), task = pick(engine.board()[view]);
      if (!task) continue;
      const group = view === "all" ? task.project ?? "" : engine.board().upcoming.find((t) => t.id === task.id)!.scheduledDate;
      if (group === null) continue;
      try { engine.moveTask(task.id, { view, sourceGroup: group, targetGroup: group, beforeId: null, expectedVersion: task.version, expectedRevision: engine.ordering().revision }); } catch { /* a group that is not the plan date */ }
    }
    clock.advance(Math.floor(next() * 16) * 3_600_000);
    engine.board(); // both start from fully generated series
    const other = new rust.TaskEngine({ db: rust.openDatabase({ path: file }).db, clock }) as any;
    open.push(other.db);
    expect(other.board()).toEqual(engine.board());
    for (const status of ["todo", "done", "cancelled"] as const) for (const view of ["all", "today", "upcoming"] as const)
      expect(other.listTasks({ status, view })).toEqual(engine.listTasks({ status, view }));
    expect(other.todayView()).toEqual(engine.todayView());
    expect(other.nextView()).toEqual(engine.nextView());
    expect(other.periodic.list()).toEqual(engine.periodic.list());
    expect(other.exportBundle()).toEqual(engine.exportBundle());
    expect(other.nextReminderAtMs()).toBe(engine.nextReminderAtMs());
  } finally { for (const db of open) db.close(); rmSync(dir, { recursive: true, force: true }); }
});
