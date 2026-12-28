import { describe, expect, it } from "vitest";
import type { Series } from "@todocue/shared";
import { captureChips, capturePayload, parseCapture } from "../src/captureParser.js";
import { ghostDates, ruleLabel } from "../src/dates.js";
import { draftPayload, newDraft, repeatRule, startRepeat, upcomingDates, validateDraft } from "../src/drafts.js";

// Wednesday 2027-01-13, 10:00 in Shanghai.
const clock = { now: "2027-01-13T02:00:00Z", timezone: "Asia/Shanghai" };
const read = (text: string) => {
  const payload = capturePayload(parseCapture(text, clock));
  return { title: payload.title, repeat: payload.repeat, startDate: payload.startDate, time: payload.scheduledTime };
};

describe("typed repeat rules", () => {
  it.each([
    ["每月5号还房贷", { kind: "monthly", day: 5 }, "2027-02-05"],
    ["每个月 20 日 9点 交水电费", { kind: "monthly", day: 20 }, "2027-01-20"],
    ["每月最后一天结账", { kind: "monthly", day: 31 }, "2027-01-31"],
    ["每月底盘点", { kind: "monthly", day: 31 }, "2027-01-31"],
    ["每年3月8日给妈妈打电话", { kind: "yearly", month: 3, day: 8 }, "2027-03-08"],
    ["每年1月2号体检", { kind: "yearly", month: 1, day: 2 }, "2028-01-02"],
    ["每个工作日写日报", { kind: "workday" }, "2027-01-13"],
    ["每3天浇花", { kind: "interval", days: 3 }, "2027-01-13"],
    ["隔天跑步", { kind: "interval", days: 2 }, "2027-01-13"],
    ["每隔一天跑步", { kind: "interval", days: 2 }, "2027-01-13"],
    ["每两周周五 15:00 复盘", { kind: "interval", days: 14 }, "2027-01-15"],
    ["每周五复盘", { kind: "weekly", weekdays: [5] }, "2027-01-15"],
    ["每天背单词", { kind: "daily" }, "2027-01-13"],
    ["pay rent every month on the 1st", { kind: "monthly", day: 1 }, "2027-02-01"],
    ["water plants every 3 days", { kind: "interval", days: 3 }, "2027-01-13"],
    ["call mum every year on March 8th", { kind: "yearly", month: 3, day: 8 }, "2027-03-08"],
    ["stand-up every workday at 9:30", { kind: "workday" }, "2027-01-14"],
  ])("reads %s", (text, repeat, startDate) => {
    expect(read(text)).toMatchObject({ repeat, startDate });
  });

  it("leaves words that only look like a rule alone", () => {
    for (const text of ["写工作日志", "3天后交稿的提纲", "月底前看看"]) {
      expect(parseCapture(text, clock).kind).toMatch(/plan|due/);
    }
    expect(parseCapture("每月5号还房贷", clock).title).toBe("还房贷");
  });

  it("says the rule back on the chip", () => {
    const chip = (text: string, language: string) => captureChips(text, clock, language, "2027-01-13")[0]?.label;
    expect(chip("每月5号 9点 还房贷", "zh-CN")).toBe("每月 5 日 09:00");
    expect(chip("每月最后一天结账", "zh-CN")).toBe("每月最后一天");
    expect(chip("每个工作日写日报", "zh-CN")).toBe("工作日");
    expect(chip("water plants every 3 days", "en")).toBe("Every 3 days");
    expect(chip("明天 9点 开会", "zh-CN")).toMatch(/明天 09:00/);
  });
});

describe("the form", () => {
  const draft = { ...newDraft(undefined, "2027-01-13", "x"), scheduledMode: "date" as const, scheduledDate: "2027-01-20" };

  it("starts from the planned day", () => {
    expect(startRepeat(draft)).toEqual({ start: "2027-01-20", weekdays: [3], monthDay: 20 });
  });

  it("builds each rule and refuses an interval that makes no sense", () => {
    const rule = (patch: object) => repeatRule({ ...draft, ...patch });
    expect(rule({ repeat: "none" })).toBeNull();
    expect(rule({ repeat: "monthly", monthDay: 31 })).toEqual({ kind: "monthly", day: 31 });
    expect(rule({ repeat: "yearly", start: "2027-03-08" })).toEqual({ kind: "yearly", month: 3, day: 8 });
    expect(rule({ repeat: "workday" })).toEqual({ kind: "workday" });
    expect(rule({ repeat: "interval", every: "14" })).toEqual({ kind: "interval", days: 14 });
    for (const every of ["1", "", "3.5", "400", "x"]) {
      expect(rule({ repeat: "interval", every })).toBeNull();
      expect(validateDraft({ ...draft, repeat: "interval", every }, "zh-CN")).toBe("间隔须为 2 到 365 天");
    }
    expect(draftPayload({ ...draft, repeat: "monthly", monthDay: 5, start: "2027-01-20" })).toMatchObject({ repeat: { kind: "monthly", day: 5 }, startDate: "2027-01-20" });
  });

  it("previews the next days", () => {
    expect(upcomingDates({ kind: "monthly", day: 31 }, "2027-01-13", "2027-01-13", "")).toEqual(["2027-01-31", "2027-02-28", "2027-03-31"]);
    expect(upcomingDates({ kind: "workday" }, "2027-02-03", "2027-01-13", "")).toEqual(["2027-02-03", "2027-02-04", "2027-02-14"]);
    expect(upcomingDates({ kind: "yearly", month: 9, day: 1 }, "2027-01-13", "2027-01-13", "2028-01-01")).toEqual(["2027-09-01"]);
  });
});

it("projects later occurrences onto the calendar", () => {
  const series = { id: "s", status: "active", startDate: "2027-01-05", endDate: null, generatedThrough: "2027-02-12", rule: { kind: "monthly", day: 5 } } as unknown as Series;
  expect(ghostDates(series, "2027-01-01", "2027-04-30", new Set())).toEqual(["2027-03-05", "2027-04-05"]);
});

it("names rules in both languages", () => {
  expect(ruleLabel({ kind: "yearly", month: 3, day: 8 }, "zh-CN")).toBe("每年 3 月 8 日");
  expect(ruleLabel({ kind: "yearly", month: 3, day: 8 }, "en")).toBe("Yearly on Mar 8");
  expect(ruleLabel({ kind: "monthly", day: 31 }, "en")).toBe("Last day of the month");
  expect(ruleLabel({ kind: "interval", days: 3 }, "zh-CN")).toBe("每 3 天");
});
