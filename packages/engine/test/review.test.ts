import { describe, expect, it } from "vitest";
import { FocusStore, weekReview } from "../src/index.js";
import { makeEngine } from "./helpers.js";

// A Wednesday; the week runs from 2027-01-11 to 2027-01-17.
const start = { now: "2027-01-13T02:00:00Z" };
const DAY = 86_400_000;

describe("putting a task off", () => {
  it("counts each later day, also for tasks that only have a deadline", () => {
    const { engine, clock } = makeEngine(start);
    const { task } = engine.createTask({ title: "报销", dueDate: "2027-01-13" });
    expect(task.deferrals).toBeUndefined();
    expect(engine.updateTask(task.id, { dueDate: "2027-01-14" }).deferrals).toBe(1);
    clock.advance(DAY);
    expect(engine.updateTask(task.id, { scheduledDate: "2027-01-15", dueDate: "2027-01-15" }).deferrals).toBe(2);
    // Another time on the same day, and an earlier day, are not a put-off.
    expect(engine.updateTask(task.id, { scheduledAt: "2027-01-15T18:00" }).deferrals).toBe(2);
    clock.advance(DAY / 2);
    expect(engine.updateTask(task.id, { scheduledDate: "2027-01-14" }).deferrals).toBe(2);
    expect(engine.listTasks().find((item) => item.id === task.id)?.deferrals).toBe(2);
    expect(engine.getTask(task.id).deferrals).toBe(2);
  });

  it("does not count taking a plan away, or an undo that falls back to the deadline", () => {
    const { engine } = makeEngine(start);
    const { task } = engine.createTask({ title: "续签", scheduledDate: "2027-01-13", dueDate: "2027-01-20" });
    expect(engine.updateTask(task.id, { scheduledDate: null }).deferrals).toBeUndefined();
    engine.updateTask(task.id, { scheduledDate: "2027-01-14", dueDate: "2027-01-22" });
    expect(engine.updateTask(task.id, { scheduledDate: null, dueDate: "2027-01-20" }).deferrals).toBeUndefined();
  });

  it("takes the count back when the move is undone right away", () => {
    const { engine, clock } = makeEngine(start);
    const { task } = engine.createTask({ title: "写周报", scheduledDate: "2027-01-13" });
    engine.updateTask(task.id, { scheduledDate: "2027-01-14" });
    clock.advance(5_000);
    expect(engine.updateTask(task.id, { scheduledDate: "2027-01-13" }).deferrals).toBeUndefined();
    expect(engine.db.prepare("SELECT count(*) FROM task_deferrals").pluck().get()).toBe(0);
    engine.updateTask(task.id, { scheduledDate: "2027-01-14" });
    clock.advance(11 * 60_000);
    expect(engine.updateTask(task.id, { scheduledDate: "2027-01-13" }).deferrals).toBe(1);
  });

  it("keeps the history through the Trash", () => {
    const { engine } = makeEngine(start);
    const { task } = engine.createTask({ title: "体检", scheduledDate: "2027-01-13" });
    engine.updateTask(task.id, { scheduledDate: "2027-01-14" });
    const { version } = engine.deleteTask(task.id);
    expect(engine.db.prepare("SELECT count(*) FROM trash_task_deferrals").pluck().get()).toBe(1);
    expect(engine.restoreTask(task.id, version).deferrals).toBe(1);
    expect(weekReview(engine).deferred).toEqual([{ id: task.id, title: "体检", status: "todo", count: 1, total: 1 }]);
  });
});

describe("the weekly review", () => {
  it("adds up what was done, focused on and put off, day by day", () => {
    const { engine, clock } = makeEngine({ ...start, now: "2027-01-05T02:00:00Z" });
    const finish = (title: string, project?: string) => {
      const { task } = engine.createTask({ title, ...(project ? { project } : {}) });
      engine.completeTask(task.id);
      clock.advance(1_000);
    };
    finish("上周二");
    clock.set("2027-01-08T02:00:00Z");
    finish("上周五");
    clock.set("2027-01-11T02:00:00Z");
    finish("方案", "网站改版");
    clock.set("2027-01-13T02:00:00Z");
    finish("评审", "网站改版");
    finish("买菜");
    const { task: open } = engine.createTask({ title: "报销", project: "行政", scheduledDate: "2027-01-13" });
    const focus = new FocusStore(engine);
    focus.start({ taskId: open.id, minutes: 25 });
    clock.advance(25 * 60_000);
    focus.reconcile();
    focus.start({ minutes: 50 });
    const session = focus.snapshot().active!;
    clock.advance(10 * 60_000);
    focus.act("finish", { id: session.id, expectedVersion: session.version });
    engine.updateTask(open.id, { scheduledDate: "2027-01-14" });

    const review = weekReview(engine);
    expect([review.from, review.to, review.today]).toEqual(["2027-01-11", "2027-01-17", "2027-01-13"]);
    expect(review.days.map((day) => [day.completed, day.focusMinutes])).toEqual([[1, 0], [0, 0], [2, 35], [0, 0], [0, 0], [0, 0], [0, 0]]);
    expect([review.completed, review.created, review.focusMinutes]).toEqual([3, 4, 35]);
    // Last week only up to its Wednesday: Friday's task does not count yet.
    expect(review.previous).toEqual({ completed: 1, focusMinutes: 0 });
    expect(review.projects).toEqual([
      { project: "网站改版", completed: 2, focusMinutes: 0 },
      { project: null, completed: 1, focusMinutes: 10 },
      { project: "行政", completed: 0, focusMinutes: 25 },
    ]);
    expect(review.done.map((task) => task.title)).toEqual(["方案", "评审", "买菜"]);
    expect(review.deferred).toMatchObject([{ title: "报销", count: 1, total: 1 }]);

    const last = weekReview(engine, "2027-01-10");
    expect([last.from, last.completed, last.previous.completed]).toEqual(["2027-01-04", 2, 0]);
    expect(() => weekReview(engine, "2027-02-30")).toThrow(/invalid date/);
  });

  it("keeps focused time when its task is purged, and drops it after a year", () => {
    const { engine, clock } = makeEngine(start);
    const { task } = engine.createTask({ title: "读书" });
    const focus = new FocusStore(engine);
    focus.start({ taskId: task.id, minutes: 30 });
    clock.advance(30 * 60_000);
    focus.reconcile();
    const { version } = engine.deleteTask(task.id);
    engine.purgeTask(task.id, version);
    expect(weekReview(engine).focusMinutes).toBe(30);
    clock.advance(401 * DAY);
    engine.maintain();
    expect(engine.db.prepare("SELECT count(*) FROM focus_days").pluck().get()).toBe(0);
  });
});
