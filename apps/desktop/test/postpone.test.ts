import { describe, expect, it, vi } from "vitest";
import type { Task } from "@todocue/shared";
import type { MenuItem } from "../src/menuModel.js";
import { missedDeadline, nextMonday, postponeChoices, postponeMessage, postponePatch, unplanPatch, type PostponeTarget } from "../src/postpone.js";
import { postponeMenuItems } from "../src/taskMenu.js";

const zone = "Asia/Shanghai";
const THURSDAY = "2026-12-24";
const at = (day: string, time: string) => Date.parse(`${day}T${time}:00+08:00`);
const task = (patch: Partial<Task> = {}): Task => ({
  id: "t", title: "task", status: "todo", version: 4, timezone: zone, priority: "none",
  seriesId: null, scheduledDate: null, scheduledAt: null, dueDate: null, dueAt: null, reminderAt: null, ...patch,
}) as Task;
const offered = (subject: Task, day: string, time: string) =>
  postponeChoices(subject, day, "zh-CN", at(day, time), false).map((choice) => `${choice.key} ${choice.at}`);

describe("the moments offered", () => {
  it("fit the time of day", () => {
    expect(offered(task(), THURSDAY, "14:10")).toEqual(["later 16:30", "tonight 20:00", "tomorrow 周五", "weekend 12月26日", "nextWeek 12月28日"]);
    expect(offered(task(), THURSDAY, "19:10").slice(0, 2)).toEqual(["later 21:30", "tomorrow 周五"]);
    expect(offered(task(), THURSDAY, "22:10")[0]).toBe("tomorrow 周五");
    // "Later" would be eight in the evening, which is what "tonight" is.
    expect(offered(task(), THURSDAY, "17:45").slice(0, 2)).toEqual(["tonight 20:00", "tomorrow 周五"]);
  });

  it("fit the weekday, and never name one day twice", () => {
    expect(offered(task(), "2026-12-25", "23:00")).toEqual(["tomorrow 周六", "nextWeek 12月28日"]);
    expect(offered(task(), "2026-12-27", "23:00")).toEqual(["tomorrow 周一"]);
    expect(nextMonday("2026-12-28")).toBe("2027-01-04");
  });

  it("leave out the day it is planned for, and offer today to a task that is ahead", () => {
    expect(offered(task({ scheduledDate: "2026-12-25" }), THURSDAY, "14:10")).toEqual(["today 周四", "weekend 12月26日", "nextWeek 12月28日"]);
    expect(offered(task({ scheduledAt: "2026-12-24T01:30:00.000Z" }), THURSDAY, "22:10")[0]).toBe("tomorrow 周五 09:30");
  });

  it("say which deadline they would miss", () => {
    const due = task({ dueDate: "2026-12-26" });
    expect(postponeChoices(due, THURSDAY, "zh-CN", at(THURSDAY, "22:10")).map((choice) => choice.misses)).toEqual([null, null, "2026-12-26"]);
    const timed = task({ dueAt: "2026-12-24T10:00:00.000Z" }); // 18:00
    expect(postponeChoices(timed, THURSDAY, "zh-CN", at(THURSDAY, "14:10")).slice(0, 3).map((choice) => choice.misses)).toEqual([null, THURSDAY, null]);
    expect(missedDeadline(task({ dueDate: "2026-12-20" }), { date: "2026-12-30" }, THURSDAY)).toBeNull();
  });
});

describe("what a choice writes", () => {
  const now = at(THURSDAY, "14:10");

  it("calls at that time when it is later today", () => {
    expect(postponePatch(task({ scheduledDate: THURSDAY }), { date: THURSDAY, time: "20:00", remind: true }, THURSDAY, now)).toMatchObject({
      expectedVersion: 4, scheduledDate: null, scheduledAt: "2026-12-24T12:00:00.000Z", reminderAt: "2026-12-24T12:00:00.000Z", timezone: zone,
    });
  });

  it("keeps the time of day and takes the reminder along to another day", () => {
    const subject = task({ scheduledAt: "2026-12-24T06:30:00.000Z", reminderAt: "2026-12-24T06:20:00.000Z", dueDate: "2026-12-31" });
    const patch = postponePatch(subject, { date: "2026-12-28" }, THURSDAY, now);
    expect(patch).toMatchObject({ scheduledAt: "2026-12-28T06:30:00.000Z", reminderAt: "2026-12-28T06:20:00.000Z" });
    expect(patch).not.toHaveProperty("dueDate"); // still ahead: a promise
  });

  it("moves a deadline that has passed, so that the task stops being overdue", () => {
    const patch = postponePatch(task({ scheduledDate: "2026-12-22", dueDate: "2026-12-22" }), { date: "2026-12-25" }, THURSDAY, now);
    expect(patch).toMatchObject({ scheduledDate: "2026-12-25", dueDate: "2026-12-25", dueAt: null });
  });

  it("moves today's deadline to another day, so that the task leaves today, but not to tonight", () => {
    const due = task({ scheduledDate: THURSDAY, dueAt: "2026-12-24T15:50:00.000Z" });
    expect(postponePatch(due, { date: "2026-12-25" }, THURSDAY, now)).toMatchObject({ scheduledDate: "2026-12-25", dueDate: "2026-12-25", dueAt: null });
    expect(postponePatch(due, { date: THURSDAY, time: "20:00", remind: true }, THURSDAY, now)).not.toHaveProperty("dueAt");
    // Planned ahead already, it is in today's list for its deadline only.
    expect(offered(task({ scheduledDate: "2026-12-25", dueDate: THURSDAY }), THURSDAY, "14:10")).toContain("tomorrow 周五");
  });

  it("can drop the time, and the day", () => {
    expect(postponePatch(task({ scheduledAt: "2026-12-24T06:30:00.000Z" }), { date: "2026-12-25", time: null }, THURSDAY, now)).toMatchObject({ scheduledDate: "2026-12-25", scheduledAt: null });
    expect(unplanPatch(task({ scheduledDate: THURSDAY, reminderAt: "2026-12-24T12:00:00.000Z" }))).toEqual({ expectedVersion: 4, scheduledDate: null, scheduledAt: null, reminderAt: null });
    expect(unplanPatch(task({ scheduledDate: THURSDAY }))).not.toHaveProperty("reminderAt");
  });
});

describe("the words around it", () => {
  it("say when it comes back", () => {
    const say = (target: PostponeTarget, patch: Partial<Task> = {}, language = "zh-CN") => postponeMessage(task(patch), target, THURSDAY, language, at(THURSDAY, "14:10"), false);
    expect(say({ date: THURSDAY, time: "20:00", remind: true })).toBe("今晚 20:00 再提醒你");
    expect(say({ date: THURSDAY, time: "16:30", remind: true })).toBe("今天 16:30 再提醒你");
    expect(say({ date: "2026-12-25" })).toBe("已推迟到明天");
    expect(say({ date: "2026-12-25" }, { dueDate: THURSDAY })).toBe("已推迟到明天，截止日顺延");
    expect(say({ date: "2026-12-27" }, { dueDate: "2026-12-26" })).toContain("，晚于截止日");
    expect(say({ date: THURSDAY, time: "20:00", remind: true }, { dueDate: "2026-12-22" })).toBe("今晚 20:00 再提醒你");
    expect(say({ date: "2026-12-25" }, {}, "en")).toBe("Moved to tomorrow");
    expect(say({ date: "2026-12-28", time: "09:00", remind: true }, {}, "en")).toBe("Reminding you Mon, Dec 28 09:00");
  });

  it("writes times the way the computer does", () => {
    expect(postponeChoices(task(), THURSDAY, "en", at(THURSDAY, "14:10"), true)[0]!.at).toBe("4:30 PM");
    expect(postponeMessage(task(), { date: THURSDAY, time: "20:00", remind: true }, THURSDAY, "en", at(THURSDAY, "14:10"), true)).toBe("Reminding you today 8:00 PM");
  });

  it("ends the menu with any other day and with none; a repeating task is skipped instead", () => {
    const run = { onPick: vi.fn(), onCustom: vi.fn(), onUnplan: vi.fn(), onSkip: vi.fn() };
    const menu = (subject: Task): MenuItem[] => postponeMenuItems(subject, { language: "zh-CN", today: THURSDAY, now: at(THURSDAY, "14:10"), disabled: false, ...run });
    const ids = (subject: Task) => menu(subject).flatMap((item) => (item.kind === "item" ? [item.id] : []));
    expect(ids(task())).toEqual(["later", "tonight", "tomorrow", "weekend", "nextWeek", "custom"]);
    expect(ids(task({ scheduledDate: THURSDAY })).slice(-2)).toEqual(["custom", "unplan"]);
    expect(ids(task({ scheduledDate: THURSDAY, seriesId: "s" })).slice(-2)).toEqual(["custom", "skip"]);
    // Late, it needs an answer: without a day it would still be on top as overdue.
    expect(ids(task({ scheduledDate: THURSDAY, dueDate: "2026-12-22" }))).not.toContain("unplan");
    const [title, first] = menu(task());
    expect(title).toEqual({ kind: "title", label: "推迟到" });
    if (first?.kind === "item") first.onSelect();
    expect(run.onPick).toHaveBeenCalledWith(expect.objectContaining({ key: "later" }));
    const note = (subject: Task, id: string) => menu(subject).flatMap((item) => (item.kind === "item" && item.id === id ? [item.note] : []))[0];
    expect(note(task({ dueDate: "2026-12-25" }), "weekend")).toBe("晚于截止日 明天");
    expect(note(task({ dueAt: "2026-12-24T10:00:00.000Z" }), "tonight")).toBe("晚于截止时间");
    expect(note(task({ dueDate: THURSDAY }), "tomorrow")).toBeUndefined();
  });
});
