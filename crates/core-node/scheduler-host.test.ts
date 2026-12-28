import { describe, expect, it, onTestFinished, vi } from "vitest";
import { randomUUID } from "node:crypto";
import { buildApp } from "./app.js";
import { MemoryNotifier, Scheduler, systemClock, TaskEngine, TRASH_RETENTION_MS, openDatabase } from "./bridge.js";

function fixture(now = "2026-09-07T01:00:00Z") {
  vi.useFakeTimers();
  vi.setSystemTime(new Date(now));
  const { db } = openDatabase({ path: ":memory:" });
  const engine = new TaskEngine({ db, clock: systemClock, timezone: "Asia/Shanghai" }) as any;
  const notifier = new MemoryNotifier(), log = vi.fn();
  const scheduler = new Scheduler({ engine, notifier, log });
  onTestFinished(() => { scheduler.stop(); vi.useRealTimers(); db.close(); });
  /** Core methods called since, by name. */
  const calls = () => { const spy = vi.spyOn(engine, "call"); return () => spy.mock.calls.map(([method]) => method as string); };
  return { db, engine, notifier, log, scheduler, calls };
}
const advance = (ms: number) => vi.advanceTimersByTimeAsync(ms);
const after = (ms: number) => new Date(Date.now() + ms).toISOString();
/** Reads only the scheduler's own clock state; none of these opens a statement. */
const NO_SQL = ["scheduler.jumped", "scheduler.observe", "scheduler.log"];

describe("scheduler on the Rust core", () => {
  it.each([false, true])("touches no data in an idle hour (distant task: %s)", async (distant) => {
    const { engine, scheduler, calls, log } = fixture();
    if (distant) engine.createTask({ title: "later", reminderAt: after(7 * 86400_000) });
    scheduler.start();
    await advance(0);
    const made = calls();
    await advance(3600_000);
    expect(made().filter((method) => !NO_SQL.includes(method))).toEqual([]);
    expect(scheduler.nextTickAt).toBe(Date.parse("2026-09-07T16:00:00Z"));
    expect(log).not.toHaveBeenCalled();
    expect(vi.getTimerCount()).toBe(1);
    scheduler.stop();
    engine.createTask({ title: "stopped", reminderAt: after(10) });
    await advance(100);
    expect(vi.getTimerCount()).toBe(0);
  });

  it("defers an unanswered cue through a closed window in two passes", async () => {
    const { engine, scheduler, calls } = fixture();
    const rule = engine.periodic.create({ title: "break", mode: "after_completion", intervalMinutes: 1, followUpMinutes: 2,
      windows: [{ start: "09:00", end: "09:02" }, { start: "09:05", end: "09:10" }] });
    scheduler.start();
    await advance(63_000);
    expect(engine.periodic.get(rule.id).currentOccurrence.delivery).toBe("submitted");
    expect(scheduler.nextTickAt).toBe(Date.parse("2026-09-07T01:05:00Z"));
    const made = calls();
    await advance(237_001);
    expect(engine.periodic.get(rule.id).currentOccurrence).toMatchObject({ delivery: "offered", round: 2 });
    expect(made().filter((method) => method === "scheduler.begin")).toHaveLength(2);
  });

  it("rolls over a paused rule in its timezone before the engine's midnight, then its own day once", async () => {
    const { engine, scheduler } = fixture("2026-09-07T14:59:58Z");
    const rule = engine.periodic.create({ title: "Tokyo", intervalMinutes: 30, timezone: "Asia/Tokyo" });
    engine.periodic.action(rule.id, { action: "pause_today" });
    const dates: (string | null)[] = [];
    engine.onEvent((event: any) => { if (event.type === "day.changed") dates.push(event.id); });
    scheduler.start();
    await advance(2000);
    expect(engine.periodic.get(rule.id)).toMatchObject({ stateDate: "2026-09-08", nextFireAt: "2026-09-08T00:30:00.000Z" });
    expect(dates).toEqual([]);
    await advance(3600_000);
    expect(dates).toEqual(["2026-09-08"]);
  });

  it("backs off after a failure to plan, says so, and resumes by itself", async () => {
    const { db, scheduler, log } = fixture();
    scheduler.start();
    await advance(0);
    db.exec("ALTER TABLE reminders RENAME TO away");
    scheduler.setReminderHome("/nowhere"); // asks for a new plan
    expect(log).toHaveBeenCalledWith(expect.stringContaining("scheduler planning failed"));
    db.exec("ALTER TABLE away RENAME TO reminders");
    await advance(5001);
    expect(scheduler.nextTickAt).toBe(Date.parse("2026-09-07T16:00:00Z"));
  });

  it("logs a failing pass instead of rejecting, and tries again", async () => {
    const { db, scheduler, log } = fixture();
    db.exec("ALTER TABLE periodic_reminders RENAME TO away");
    scheduler.start();
    await advance(20);
    expect(log).toHaveBeenCalledWith(expect.stringMatching(/scheduler tick failed.*periodic_reminders/));
    db.exec("ALTER TABLE away RENAME TO periodic_reminders");
    log.mockClear();
    await advance(5001);
    expect(log).not.toHaveBeenCalled();
    expect(scheduler.nextTickAt).toBe(Date.parse("2026-09-07T16:00:00Z"));
  });

  it("empties old Trash when it starts and when the local day changes", async () => {
    const { engine, scheduler } = fixture();
    const trash = (title: string) => engine.deleteTask(engine.createTask({ title }).task.id);
    trash("old");
    vi.setSystemTime(Date.now() + TRASH_RETENTION_MS + 1000);
    trash("newer");
    scheduler.start();
    expect(engine.listTrash().map((task: any) => task.title)).toEqual(["newer"]);
    scheduler.stop();
    const next = new Scheduler({ engine, notifier: new MemoryNotifier() });
    vi.setSystemTime(Date.now() + TRASH_RETENTION_MS + 1000);
    await next.tick();
    expect(engine.listTrash()).toEqual([]);
  });
});

it("rolls back tasks, idempotency and events when a checklist cannot be stored", async () => {
  const { db } = openDatabase({ path: ":memory:" });
  const engine = new TaskEngine({ db, clock: systemClock, timezone: "UTC" }) as any;
  const app = buildApp({ engine, notifier: new MemoryNotifier(), token: "t", doctorInfo: () => ({ home: "", databasePath: "", schemaVersion: 9, baseUrl: "" }) });
  onTestFinished(async () => { await app.close(); db.close(); });
  const payload = { template: { title: "Report", items: ["Draft"], subtasks: ["Review"] }, requestId: randomUUID() };
  const apply = () => app.inject({ method: "POST", url: "/v1/checklists/apply", headers: { authorization: "Bearer t" }, payload });
  const listener = vi.fn();
  engine.onEvent(listener);
  db.exec("ALTER TABLE task_checklists RENAME TO away");
  const failed = await apply();
  expect(failed.statusCode).toBe(500);
  expect(failed.json()).toEqual({ error: { code: "INTERNAL", message: "internal error" } });
  db.exec("ALTER TABLE away RENAME TO task_checklists");
  expect(listener).not.toHaveBeenCalled();
  expect(engine.listTasks()).toHaveLength(0);
  expect((await apply()).statusCode).toBe(200);
  expect((await apply()).statusCode).toBe(200);
  expect(engine.listTasks()).toHaveLength(2);
});
