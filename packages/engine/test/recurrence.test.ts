import { describe, expect, it } from "vitest";
import { CreateTaskInput, isWorkday, nextOccurrence, occursOn, type RecurrenceRule } from "@todocue/shared";
import { makeEngine } from "./helpers.js";

const dates = (engine: ReturnType<typeof makeEngine>["engine"], seriesId: string) =>
  engine.getSeriesTasks(seriesId).map((task) => task.occurrenceDate);

describe("repeat rules", () => {
  it("knows the holidays and make-up workdays the State Council announced", () => {
    expect(["2027-02-04", "2027-02-05", "2027-02-13", "2027-02-14", "2027-02-15"].map(isWorkday)).toEqual([true, false, false, true, true]);
    expect(isWorkday("2026-10-10")).toBe(true);
    // Not announced yet: Monday to Friday.
    expect([isWorkday("2031-10-01"), isWorkday("2031-10-04")]).toEqual([true, false]);
  });

  it("uses the last day of a month that is too short", () => {
    const monthly: RecurrenceRule = { kind: "monthly", day: 31 };
    expect(nextOccurrence(monthly, "2027-02-01", "2027-02-01")).toBe("2027-02-28");
    expect(nextOccurrence(monthly, "2027-02-01", "2027-03-01")).toBe("2027-03-31");
    const leap: RecurrenceRule = { kind: "yearly", month: 2, day: 29 };
    expect(nextOccurrence(leap, "2027-01-01", "2027-01-01")).toBe("2027-02-28");
    expect(nextOccurrence(leap, "2027-01-01", "2027-03-01")).toBe("2028-02-29");
  });

  it("counts intervals from the start date and never before it", () => {
    const rule: RecurrenceRule = { kind: "interval", days: 3 };
    expect(nextOccurrence(rule, "2026-12-30", "2026-12-31")).toBe("2027-01-02");
    expect(occursOn(rule, "2026-12-30", "2026-12-27")).toBe(false);
  });

  it("makes monthly instances one at a time, however far away they are", () => {
    const { engine, clock } = makeEngine({ now: "2027-01-10T01:00:00Z" });
    const { task, series } = engine.createTask({ title: "还房贷", repeat: { kind: "monthly", day: 5 }, reminderTime: "09:00" });
    expect(task.occurrenceDate).toBe("2027-02-05");
    expect(task.reminderAt).toBe("2027-02-05T01:00:00.000Z");
    expect(engine.getSeries(series!.id).rule).toEqual({ kind: "monthly", day: 5 });
    clock.advance(40 * 86_400_000);
    engine.ensureSeriesInstances();
    expect(dates(engine, series!.id)).toEqual(["2027-02-05", "2027-03-05"]);
  });

  it("shows a yearly task's next date once, and the following one only after it has passed", () => {
    const { engine, clock } = makeEngine({ now: "2027-01-10T01:00:00Z" });
    const { task, series } = engine.createTask({ title: "妈妈生日", repeat: { kind: "yearly", month: 9, day: 1 } });
    expect(task.occurrenceDate).toBe("2027-09-01");
    engine.completeTask(task.id);
    clock.set("2027-08-20T01:00:00Z");
    engine.ensureSeriesInstances();
    expect(dates(engine, series!.id)).toEqual(["2027-09-01"]);
    clock.set("2027-09-02T01:00:00Z");
    engine.ensureSeriesInstances();
    expect(dates(engine, series!.id)).toEqual(["2027-09-01", "2028-09-01"]);
  });

  it("leaves out holidays and works the make-up days", () => {
    const { engine } = makeEngine({ now: "2027-01-28T01:00:00Z" });
    const { series } = engine.createTask({ title: "打卡", repeat: { kind: "workday" } });
    const days = dates(engine, series!.id);
    expect(days).toContain("2027-01-31");
    expect(days).toContain("2027-02-14");
    expect(days.some((day) => day! >= "2027-02-05" && day! <= "2027-02-13")).toBe(false);
  });

  it("does not make anything before a start that is months away", () => {
    const { engine, clock } = makeEngine({ now: "2027-01-10T01:00:00Z" });
    const { task, series } = engine.createTask({ title: "晨跑", repeat: { kind: "daily" }, startDate: "2027-06-01" });
    expect(task.occurrenceDate).toBe("2027-06-01");
    clock.advance(3 * 86_400_000);
    engine.ensureSeriesInstances();
    expect(dates(engine, series!.id)).toEqual(["2027-06-01"]);
  });

  it("refuses rules that never happen or are out of range", () => {
    const { engine } = makeEngine({ now: "2027-01-10T01:00:00Z" });
    expect(() => engine.createTask({ title: "x", repeat: { kind: "yearly", month: 9, day: 1 }, endDate: "2027-08-01" })).toThrow(/no instances/);
    for (const repeat of [{ kind: "interval", days: 1 }, { kind: "monthly", day: 32 }, { kind: "yearly", month: 13, day: 1 }, { kind: "hourly" }]) {
      expect(CreateTaskInput.safeParse({ title: "x", repeat }).success).toBe(false);
    }
  });
});
