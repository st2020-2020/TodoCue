import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";
import type { Task } from "@todocue/shared";
import { defaultQuickOptions, nextReminder, quickPlan, untilLabel, WindowsDay, WindowsEmpty, WindowsNext, WindowsQuickOptions, WindowsViews } from "../src/WindowsHome.js";
import { TaskMetadata } from "../src/metadata.js";

const home = {
  onCompleted: () => {},
  onReminders: () => {},
  language: "zh-CN",
  context: { now: "2026-12-12T03:00:00.000Z", timezone: "America/New_York" },
  count: 3,
  completed: 1,
};

describe("Windows task overview", () => {
  it("uses the board date for quick add and preserves priority across a year boundary", () => {
    expect(quickPlan("2026-12-31", defaultQuickOptions)).toEqual({ scheduledDate: "2026-12-31", priority: "none" });
    for (const priority of ["none", "low", "medium", "high"] as const) {
      expect(quickPlan("2026-12-31", { tomorrow: true, priority })).toEqual({ scheduledDate: "2027-01-01", priority });
    }
  });

  it("offers quick controls or a smart preview, never both", () => {
    const renderOptions = (smart: boolean) => renderToStaticMarkup(createElement(WindowsQuickOptions, {
      language: "zh-CN", smart, options: { tomorrow: true, priority: "medium" }, onChange: () => {},
    }));
    expect(renderOptions(false)).toContain('aria-pressed="true">明天');
    expect(renderOptions(false)).toContain('value="medium" selected="">重要');
    expect(renderOptions(true)).toContain("按回车预览");
    expect(renderOptions(true)).not.toContain("<select");
  });

  it("removes only redundant day labels from Today, not due dates, projects or other days", () => {
    const metadata = (scheduledDate: string, compactToday = true) => renderToStaticMarkup(createElement(TaskMetadata, {
      language: "zh-CN", today: "2026-12-12", compactToday,
      task: { scheduledDate, priority: "high", dueDate: "2026-12-13", timezone: "UTC", project: "设计", attachments: [] } as Task,
    }));
    const compact = metadata("2026-12-12");
    expect(compact).not.toContain("今天");
    expect(compact).toContain("截止 明天");
    expect(compact).toContain("设计");
    expect(metadata("2026-12-13")).toContain("</svg>明天</span>");
    expect(metadata("2026-12-12", false)).toContain("今天");
  });

  it("starts every detail with a sign, so the words of all rows stand on one line", () => {
    const markup = renderToStaticMarkup(createElement(TaskMetadata, {
      language: "zh-CN", today: "2026-12-12", compactToday: true,
      task: { status: "todo", scheduledDate: "2026-12-10", dueDate: "2026-12-10", priority: "medium", timezone: "UTC", project: "设计", estimateMinutes: 30,
        reminderAt: "2026-12-12T09:30:00.000Z", seriesId: "s", attachments: [{}] } as unknown as Task,
    }));
    expect(markup.match(/<span/g)!.length - 1).toBe(markup.match(/<svg/g)!.length);
    expect(markup.match(/<span[^>]*>(?!<)/g)).toBeNull();
    for (const text of ["逾期 2 天", "重要", "设计", "30", "9:30"]) expect(markup).toContain(text);
  });

  it("uses the board's local day and fills the ring by what is done", () => {
    const markup = renderToStaticMarkup(createElement(WindowsDay, home));
    expect(markup).toContain("12月11日 周五");
    expect(markup).toContain("今天已完成 1 件，还有 3 件");
    expect(markup).toContain("1 / 4");
    expect(markup).toContain("stroke-dashoffset:0.75");
    expect(renderToStaticMarkup(createElement(WindowsDay, { ...home, count: 0, completed: 0 }))).toContain("stroke-dashoffset:1;opacity:0");
  });

  it("names the next reminder, whatever day it is on, and how far off it is", () => {
    const now = Date.parse("2099-12-12T03:00:00.000Z");
    const task = (id: string, reminderAt: string | null, status = "todo") => ({ id, title: id, status, reminderAt }) as unknown as Task;
    const tasks = [task("later", "2099-12-14T03:00:00.000Z"), task("past", "2099-12-12T02:59:00.000Z"), task("done", "2099-12-12T03:05:00.000Z", "done"),
      task("soon", "2099-12-12T03:25:00.000Z"), task("none", null)];
    expect(nextReminder(tasks, now)?.id).toBe("soon");
    expect(nextReminder([], now)).toBeUndefined();
    const day = (list: Task[]) => renderToStaticMarkup(createElement(WindowsDay, { ...home, context: { now: new Date(now).toISOString(), timezone: "UTC" }, tasks: list }));
    expect(day(tasks)).toContain("25 分钟后提醒");
    expect(day(tasks.slice(0, 1))).toContain("2 天后提醒");
    expect(day(tasks.slice(0, 1))).toContain("12月14日");
    expect(day([])).toContain("暂时没有提醒");
    expect([59_000, 60 * 60_000, 23.6 * 3_600_000].map((left) => untilLabel(left, false))).toEqual(["1 分钟后提醒", "1 小时后提醒", "1 天后提醒"]);
    expect(untilLabel(48 * 3_600_000, true)).toBe("in 2 days");
  });

  it("does not imply progress before loading", () => {
    expect(renderToStaticMarkup(createElement(WindowsDay, { ...home, context: undefined }))).not.toContain("win-ring");
  });

  it("marks one view as the current one", () => {
    const markup = renderToStaticMarkup(createElement(WindowsViews, { view: "upcoming", language: "zh-CN", label: (view: string) => view, onView: () => {} }));
    expect(markup.match(/aria-current="page"/g)).toHaveLength(1);
    expect(markup).toContain('aria-current="page" aria-label="upcoming"');
    expect(markup.match(/win-views-label/g)).toHaveLength(1);
    for (const view of ["today", "all"]) expect(markup).toContain(`aria-label="${view}"`);
  });

  it("puts the next task's two actions beside it and closes them while it finishes", () => {
    const task = { id: "a", title: "回复法务", scheduledDate: "2026-12-12", priority: "medium", timezone: "UTC", attachments: [] } as unknown as Task;
    const next = (finishing: boolean) => renderToStaticMarkup(createElement(WindowsNext, {
      task, today: "2026-12-12", language: "zh-CN", disabled: false, finishing, reduced: false, revealRef: { current: null },
      onOpen: () => {}, onMenu: () => {}, onComplete: () => {}, onPostpone: () => {},
    }));
    expect(next(false)).toContain("回复法务");
    expect(next(false)).toContain("推迟");
    expect(next(false)).toContain("重要");
    expect(next(false)).not.toContain("disabled");
    expect(next(true).match(/disabled/g)).toHaveLength(2);
  });

  it("distinguishes empty, completed, and filtered lists without duplicating quick add", () => {
    const empty = (language: string, completed: number, searching = false) =>
      renderToStaticMarkup(createElement(WindowsEmpty, { view: "today", language, completed, searching }));
    expect(empty("zh-CN", 0)).toContain("从一件小事开始");
    expect(empty("zh-CN", 0)).not.toContain("<button");
    expect(empty("en", 1)).toContain("All done for today");
    expect(empty("zh-CN", 1, true)).toContain("没有匹配的任务");
    expect(empty("en", 1, true)).not.toContain("All done");
  });
});
