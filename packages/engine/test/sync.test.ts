import { describe, expect, it } from "vitest";
import { SyncStore, mergeSyncData, occurrenceTaskId } from "../src/index.js";
import { makeEngine } from "./helpers.js";
import { DAY, MINUTE, START, file, history, join, settle, view, type Computer } from "./sync-computers.js";

const computer = (name: string, now = START) => join(name, makeEngine({ now }), SyncStore);

const find = (one: Computer, id: string) => one.engine.getTask(id);

describe("two computers", () => {
  it("gives the other everything a task has", () => {
    const [work, home] = [computer("a"), computer("b")];
    const { task } = work.engine.createTask({ title: "交季度方案", notes: "十二页以内", project: "季度方案", priority: "high", estimateMinutes: 90,
      scheduledAt: "2027-01-14T15:00", dueDate: "2027-01-15", reminderAt: "2027-01-14T14:50" }, { origin: "cli" });
    work.engine.db.prepare("INSERT INTO task_checklists VALUES (?, 1, ?, '[]')").run(task.id, JSON.stringify([{ id: "5f0c3a44-6d0a-4c3e-9a53-2f1f0e6a7b10", title: "收数据", checked: true }]));
    work.engine.db.prepare("INSERT INTO task_workflows VALUES (?, 1, ?, NULL)").run(task.id, JSON.stringify({ progress: "写到第三页" }));
    settle(work, home);
    expect(view(home)).toEqual(view(work));
    expect(find(home, task.id)).toMatchObject({ title: "交季度方案", origin: "cli", reminderAt: task.reminderAt, dueDate: "2027-01-15" });
    expect(home.engine.db.prepare("SELECT context FROM task_workflows").pluck().get()).toContain("第三页");
    expect(view(home).steps).toHaveLength(1);
    expect(home.engine.listReminders({ taskId: task.id }).map((reminder) => reminder.status)).toEqual(["pending"]);
  });

  it("keeps both of two changes to different things, and the later of two to the same thing", () => {
    const [work, home] = [computer("a"), computer("b")];
    const { task } = work.engine.createTask({ title: "写周报", scheduledDate: "2027-01-13" });
    settle(work, home);
    work.engine.updateTask(task.id, { title: "写周报和下周计划", project: "工作" });
    home.clock.advance(MINUTE);
    home.engine.updateTask(task.id, { scheduledDate: "2027-01-15", project: "团队" });
    // Noticed on each computer when it happened; who hears whom first does not matter.
    home.hear();
    work.clock.advance(5 * MINUTE);
    settle(work, home);
    expect(find(work, task.id)).toMatchObject({ title: "写周报和下周计划", scheduledDate: "2027-01-15", deferrals: 1 });
    expect(view(home)).toEqual(view(work));
  });

  it("does not let a computer that was off undo what happened meanwhile", () => {
    const [work, home] = [computer("a"), computer("b")];
    const { task } = work.engine.createTask({ title: "旧标题" });
    settle(work, home);
    home.engine.updateTask(task.id, { title: "周一改的" });
    home.hear(); // noticed, but offline
    work.clock.advance(2 * DAY);
    work.engine.updateTask(task.id, { title: "周三改的" });
    home.clock.advance(3 * DAY);
    settle(work, home);
    expect([find(work, task.id).title, find(home, task.id).title]).toEqual(["周三改的", "周三改的"]);
  });

  it("says nothing new when there is nothing new", () => {
    const [work, home] = [computer("a"), computer("b")];
    work.engine.createTask({ title: "一件事", scheduledDate: "2027-01-13", reminderAt: "2027-01-13T18:00" });
    work.engine.createSeries({ title: "站会", rule: { kind: "workday" }, scheduledTime: "09:30", reminderTime: "09:25" });
    settle(work, home);
    const before = [work.sync.records().rev, home.sync.records().rev];
    for (let i = 0; i < 3; i++) { work.hear(home); home.hear(work); }
    expect([work.sync.records().rev, home.sync.records().rev]).toEqual(before);
    // Only what this computer had a hand in needs sending.
    expect(home.sync.records(0, "b").count).toBe(0);
  });
});

describe("reminders on several computers", () => {
  it("stops waiting once the task is done on the other one", () => {
    const [work, home] = [computer("a"), computer("b")];
    const { task } = work.engine.createTask({ title: "回电话", reminderAt: "2027-01-13T15:00" });
    settle(work, home);
    work.engine.completeTask(task.id);
    settle(work, home);
    expect(home.engine.listReminders({ status: ["pending"] })).toEqual([]);
    expect(find(home, task.id).status).toBe("done");
  });

  it("does not repeat one that was already shown elsewhere, but does follow a new time", () => {
    const [work, home] = [computer("a"), computer("b")];
    const { task } = work.engine.createTask({ title: "吃药", reminderAt: "2027-01-13T12:00" });
    settle(work, home);
    for (const one of [work, home]) one.clock.advance(3 * 60 * MINUTE);
    work.engine.markReminderSubmitted(work.engine.dueReminders()[0]!.id, "test");
    settle(work, home);
    expect(home.engine.dueReminders()).toEqual([]);
    expect(home.engine.unhandledReminders().map((item) => item.taskId)).toEqual([task.id]);
    // A third computer that first hears of it now does not call either.
    const laptop = computer("c", "2027-01-13T05:00:00Z");
    laptop.hear(home);
    expect(laptop.engine.dueReminders()).toEqual([]);
    work.engine.snoozeTask(task.id, { minutes: 30 });
    settle(work, home);
    home.clock.advance(31 * MINUTE);
    expect(home.engine.dueReminders().map((reminder) => reminder.taskId)).toEqual([task.id]);
  });
});

describe("deleting", () => {
  it("moves it to the Trash on both, and back from either", () => {
    const [work, home] = [computer("a"), computer("b")];
    const { task } = work.engine.createTask({ title: "删错了", scheduledDate: "2027-01-13", notes: "要留着" });
    settle(work, home);
    work.clock.advance(MINUTE);
    work.engine.deleteTask(task.id);
    settle(work, home);
    expect(view(home)).toEqual(view(work));
    const trashed = home.engine.listTrash()[0]!;
    expect(trashed.title).toBe("删错了");
    home.clock.advance(2 * MINUTE);
    home.engine.restoreTask(task.id, trashed.version);
    settle(work, home);
    expect(find(work, task.id)).toMatchObject({ notes: "要留着", status: "todo" });
    expect(work.engine.listTrash()).toEqual([]);
  });

  it("deletes for good everywhere, and it does not come back from a computer that was away", () => {
    const [work, home, laptop] = [computer("a"), computer("b"), computer("c")];
    const { task } = work.engine.createTask({ title: "银行卡号" });
    settle(work, home, laptop);
    work.engine.deleteTask(task.id);
    work.engine.purgeTask(task.id, work.engine.listTrash()[0]!.version);
    settle(work, home);
    expect(home.engine.listTrash()).toEqual([]);
    settle(work, home, laptop);
    expect([work, home, laptop].map((one) => view(one).tasks.length + view(one).trash.length)).toEqual([0, 0, 0]);
    expect(JSON.stringify(work.says())).not.toContain("银行卡号");
  });

  it("clears the Trash after seven days, unless it was brought back in time", () => {
    const [work, home] = [computer("a"), computer("b")];
    const [kept, lost] = ["救回来的", "过期的"].map((title) => work.engine.createTask({ title }).task);
    settle(work, home);
    for (const task of [kept, lost]) work.engine.deleteTask(task!.id);
    settle(work, home);
    home.clock.advance(6 * DAY);
    home.engine.restoreTask(kept!.id, home.engine.listTrash().find((item) => item.id === kept!.id)!.version);
    home.hear(); // noticed, but the other one does not hear of it yet
    work.clock.advance(8 * DAY);
    home.clock.advance(2 * DAY);
    work.engine.maintain();
    work.hear();
    expect(work.engine.listTrash()).toEqual([]);
    settle(work, home);
    expect([work, home].map((one) => view(one).tasks.map((task: any) => task.title))).toEqual([["救回来的"], ["救回来的"]]);
    expect(view(home).trash).toEqual([]);
  });
});

describe("repeating tasks", () => {
  it("makes the same instances everywhere, and keeps the finished ones finished", () => {
    const [work, home] = [computer("a"), computer("b")];
    const { series, tasks } = work.engine.createSeries({ title: "喂猫", rule: { kind: "daily" } });
    expect(tasks[0]!.id).toBe(occurrenceTaskId(series.id, "2027-01-13"));
    settle(work, home);
    // Both run on alone for ten days, so both generate the same later days.
    for (const one of [work, home]) one.clock.advance(10 * DAY);
    for (const one of [work, home]) one.engine.ensureSeriesInstances();
    const last = work.engine.getSeriesTasks(series.id).at(-1)!;
    work.engine.completeTask(last.id);
    work.hear();
    for (const one of [work, home]) one.clock.advance(DAY); // the other one only notices its own instances later
    settle(work, home);
    for (const one of [work, home]) one.engine.ensureSeriesInstances();
    settle(work, home);
    expect(view(home)).toEqual(view(work));
    expect(find(home, last.id).status).toBe("done");
    expect(new Set(work.engine.getSeriesTasks(series.id).map((task) => task.occurrenceDate)).size).toBe(work.engine.getSeriesTasks(series.id).length);
  });

  it("stops on both, also the days only one of them had made", () => {
    const [work, home] = [computer("a"), computer("b")];
    const { series } = work.engine.createSeries({ title: "健身", rule: { kind: "weekly", weekdays: [1, 3, 5] } });
    settle(work, home);
    home.clock.advance(14 * DAY);
    home.engine.ensureSeriesInstances();
    home.hear();
    work.engine.stopSeries(series.id);
    settle(work, home);
    expect(home.engine.getSeries(series.id).status).toBe("stopped");
    expect(home.engine.getSeriesTasks(series.id).filter((task) => task.status === "todo" && task.occurrenceDate! > home.engine.today())).toEqual([]);
    expect(view(home)).toEqual(view(work));
  });

  it("joins instances that were made twice under different ids", () => {
    const [work, home] = [computer("a"), computer("b")];
    const { series } = work.engine.createSeries({ title: "倒垃圾", rule: { kind: "daily" }, endDate: "2027-01-14" });
    settle(work, home);
    // As older versions left it: the same day under an id of its own on each computer.
    const day = work.engine.getSeriesTasks(series.id)[0]!;
    for (const [one, id] of [[work, "t_aaaaaaaaaaaaaa"], [home, "t_bbbbbbbbbbbbbb"]] as const) {
      one.sync.reset();
      one.engine.db.exec("PRAGMA foreign_keys = OFF");
      one.engine.db.prepare("UPDATE tasks SET id = ? WHERE id = ?").run(id, day.id);
    }
    work.engine.updateTask("t_aaaaaaaaaaaaaa", { notes: "带厨余" });
    home.clock.advance(MINUTE);
    home.engine.completeTask("t_bbbbbbbbbbbbbb");
    settle(work, home);
    for (const one of [work, home]) {
      const [only, ...rest] = one.engine.getSeriesTasks(series.id).filter((task) => task.occurrenceDate === day.occurrenceDate);
      expect(rest).toEqual([]);
      expect(only!.id).toBe("t_aaaaaaaaaaaaaa");
      expect(one.engine.listTrash()).toEqual([]);
    }
    expect(view(home)).toEqual(view(work));
  });
});

describe("attachments, order and templates", () => {
  it("asks for the content of a file it only knows by name", () => {
    const [work, home] = [computer("a"), computer("b")];
    const { task } = work.engine.createTask({ title: "合同", attachments: [file("第七条"), file("附录", "b.txt")] });
    const held = work.hear().held;
    const { wanted } = home.hear(work);
    expect(wanted).toEqual(held);
    expect(find(home, task.id).attachments).toEqual([]);
    for (const { id } of wanted) {
      const content = work.sync.content(id)!;
      expect(home.sync.store(id, content.subarray(1))).toBe(false);
      expect(home.sync.store(id, content)).toBe(true);
      expect(home.sync.store(id, content)).toBe(false);
    }
    expect(home.hear(work).wanted).toEqual([]);
    settle(work, home);
    expect(view(home)).toEqual(view(work));
    work.engine.updateTask(task.id, { removeAttachmentIds: [find(work, task.id).attachments[0]!.id] });
    settle(work, home);
    expect(find(home, task.id).attachments.map((item) => item.name)).toEqual(["b.txt"]);
  });

  it("shares the order made by hand", () => {
    const [work, home] = [computer("a"), computer("b")];
    for (const title of ["一", "二", "三"]) work.engine.createTask({ title, scheduledDate: "2027-01-13" });
    settle(work, home);
    const [first, , last] = work.engine.listTasks();
    work.engine.moveTask(last!.id, { view: "all", sourceGroup: "", targetGroup: "", beforeId: first!.id, expectedVersion: last!.version, expectedRevision: work.engine.ordering().revision });
    settle(work, home);
    const order = (one: Computer) => one.engine.listTasks().map((task) => task.title);
    expect(order(work)[0]).toBe(last!.title);
    expect(order(home)).toEqual(order(work));
  });
});

describe("a restored backup", () => {
  it("counts as the newest word, and what it does not have goes to the Trash elsewhere", () => {
    const [work, home] = [computer("a"), computer("b")];
    const { task } = work.engine.createTask({ title: "备份时的标题" });
    settle(work, home);
    work.engine.updateTask(task.id, { title: "后来改坏了" });
    const later = work.engine.createTask({ title: "备份之后加的" }).task;
    settle(work, home);
    // What restoring does to the tables: the old row is back, the new one is not there.
    work.engine.db.prepare("UPDATE tasks SET title = '备份时的标题', version = version + 5 WHERE id = ?").run(task.id);
    work.engine.db.prepare("DELETE FROM tasks WHERE id = ?").run(later.id);
    settle(work, home);
    expect(find(home, task.id).title).toBe("备份时的标题");
    expect(home.engine.listTrash().map((item) => item.title)).toEqual(["备份之后加的"]);
  });
});

describe("merging", () => {
  it("is the same in any order and any number of times", () => {
    const a = { title: ["甲", 5, "a"], told: ["2027-01-02", 1, "a"] }, b = { title: ["乙", 5, "b"], told: ["2027-01-01", 9, "b"], notes: [null, 3, "b"] };
    const merged = { title: ["乙", 5, "b"], told: ["2027-01-02", 1, "a"], notes: [null, 3, "b"] };
    expect(mergeSyncData(a as never, b as never)).toEqual(merged);
    expect(mergeSyncData(b as never, a as never)).toEqual(merged);
    expect(mergeSyncData(merged as never, a as never)).toEqual(merged);
  });

  // Every kind of change on three computers that hear each other now and then: they must end up the same.
  it.each(Array.from({ length: Number(process.env.SYNC_SEEDS ?? 12) }, (_, seed) => seed))("agrees in the end, whatever happened (%i)", (seed) => {
    const all = history(seed, ["a", "b", "c"].map((name) => computer(name)));
    const [first, ...rest] = all.map(view);
    for (const other of rest) expect(other).toEqual(first);
    for (const { engine } of all) expect(engine.db.prepare("PRAGMA foreign_key_check").all()).toEqual([]);
  });
});
