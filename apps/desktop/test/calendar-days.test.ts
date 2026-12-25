import { holidayMark, type Task } from "@todocue/shared";
import { describe, expect, it } from "vitest";
import { dropDay } from "../src/calendarDrag.js";
import { calendarBucket, calendarIndex, dayFill } from "../src/dates.js";

const task = (id: string, more: Partial<Task>): Task => ({ id, title: id, notes: null, project: null, priority: "none", estimateMinutes: null, scheduledDate: null, scheduledAt: null,
  dueDate: null, dueAt: null, reminderAt: null, timezone: "Asia/Shanghai", status: "todo", completedAt: null, seriesId: null, occurrenceDate: null, attachments: [], version: 1, createdAt: "", updatedAt: "", ...more });

describe("the month at a glance", () => {
  const tasks = [
    task("late-night", { scheduledAt: "2026-12-27T16:30:00.000Z" }), // half past midnight on the 28th in Shanghai
    task("planned", { scheduledDate: "2026-12-28", dueDate: "2026-12-30" }),
    task("due", { dueDate: "2026-12-28" }),
    task("done", { scheduledDate: "2026-12-28", status: "done" }),
    task("someday", {}),
  ];
  const ids = (list: Task[]) => list.map((item) => item.id);
  it("files every task once under its day, and its deadline when that is another day", () => {
    const days = calendarIndex(tasks);
    expect([...days.keys()].sort()).toEqual(["2026-12-28", "2026-12-30"]);
    const day = days.get("2026-12-28")!;
    expect([ids(day.planned), ids(day.history), ids(day.deadlines)]).toEqual([["late-night", "planned", "due"], ["done"], []]);
    expect(ids(days.get("2026-12-30")!.deadlines)).toEqual(["planned"]);
    expect(calendarBucket(tasks, "2026-12-29")).toEqual({ planned: [], history: [], deadlines: [] });
  });
  it("stops growing at five", () => expect([0, 1, 5, 40].map(dayFill)).toEqual([0, 1, 5, 5]));
  it("knows holidays and make-up workdays", () => {
    expect(["2026-10-01", "2026-10-10", "2026-10-12", "2027-02-14", "2031-10-01"].map(holidayMark)).toEqual(["off", "work", null, "work", null]);
  });
});

describe("dropping a task on a day", () => {
  it("takes today and later, not the day it is on and not one that has passed", () => {
    expect(dropDay("2026-12-30", "2026-12-28", "2026-12-28")).toBe("2026-12-30");
    expect(dropDay("2026-12-28", "2026-12-30", "2026-12-28")).toBe("2026-12-28");
    expect(dropDay("2026-12-28", "2026-12-28", "2026-12-28")).toBeNull();
    expect(dropDay("2026-12-27", null, "2026-12-28")).toBeNull();
    expect(dropDay(undefined, null, "2026-12-28")).toBeNull();
  });
});
