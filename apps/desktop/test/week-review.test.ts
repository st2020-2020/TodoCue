import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it, vi } from "vitest";
import type { Task, WeekReview } from "@todocue/shared";
import { isStuck, postponeMessage } from "../src/postpone.js";
import { RethinkDialog } from "../src/RethinkDialog.js";
import { byDay, comparison, heights, neighbour, span, weekLabel, weeklyReport } from "../src/weekReview.js";

const review: WeekReview = {
  from: "2026-12-21", to: "2026-12-27", today: "2026-12-24", timezone: "Asia/Shanghai",
  days: ["21", "22", "23", "24", "25", "26", "27"].map((day, index) => ({ date: `2026-12-${day}`, completed: [2, 0, 1, 0, 0, 0, 0][index]!, focusMinutes: [0, 45, 0, 0, 0, 0, 0][index]! })),
  completed: 3, created: 5, focusMinutes: 45, previous: { completed: 1, focusMinutes: 45 },
  projects: [{ project: "网站改版", completed: 2, focusMinutes: 45 }, { project: null, completed: 1, focusMinutes: 0 }],
  done: [
    { id: "a", title: "方案 #1", project: "网站改版", completedAt: "2026-12-21T02:00:00.000Z" },
    { id: "b", title: "买菜", project: null, completedAt: "2026-12-21T16:30:00.000Z" },
    { id: "c", title: "评审", project: "网站改版", completedAt: "2026-12-23T02:00:00.000Z" },
  ],
  deferred: [{ id: "d", title: "报销", status: "todo", count: 2, total: 4 }, { id: "e", title: "体检", status: "done", count: 1, total: 1 }],
};

describe("the weekly review", () => {
  it("says times and weeks the way people do", () => {
    expect([span(0, "zh-CN"), span(25, "zh-CN"), span(180, "zh-CN"), span(200, "zh-CN"), span(200, "en")]).toEqual(["0 分钟", "25 分钟", "3 小时", "3 小时 20 分", "3 h 20 min"]);
    expect(weekLabel("2026-12-21", "2026-12-27", "zh-CN")).toBe("12月21日 – 27日");
    expect(weekLabel("2026-12-28", "2027-01-03", "en")).toBe("Dec 28 – Jan 3");
    expect([neighbour(review, -1), neighbour(review, 1)]).toEqual(["2026-12-14", "2026-12-28"]);
  });

  it("compares with the same days of last week, or not at all", () => {
    const pieces = (value: number) => `${value} 件`;
    expect(comparison(3, 1, "zh-CN", pieces)).toBe("比上周同期多 2 件");
    expect(comparison(1, 3, "zh-CN", pieces)).toBe("比上周同期少 2 件");
    expect(comparison(3, 3, "zh-CN", pieces)).toBe("和上周同期一样");
    expect(comparison(0, 0, "zh-CN", pieces)).toBeNull();
  });

  it("keeps small bars visible and empty days empty", () => {
    expect(heights([10, 5, 0])).toEqual([1, 0.5, 0]);
    expect(heights([100, 1])[1]).toBe(0.08);
    expect(heights([0, 0])).toEqual([0, 0]);
  });

  it("lists what was finished by local day, or for one day", () => {
    // 00:30 on the 22nd in Shanghai.
    expect(byDay(review, null).map(({ date, tasks }) => [date, tasks.map((task) => task.id)])).toEqual([["2026-12-23", ["c"]], ["2026-12-22", ["b"]], ["2026-12-21", ["a"]]]);
    expect(byDay(review, "2026-12-22").map(({ tasks }) => tasks.length)).toEqual([1]);
    expect(byDay(review, "2026-12-26")).toEqual([]);
  });

  it("writes a report by project, with titles that stay plain text", () => {
    expect(weeklyReport(review, "zh-CN")).toBe([
      "# 周报 2026-12-21 – 2026-12-27", "", "完成 3 件 · 新增 5 件 · 专注 45 分钟", "", "## 完成", "", "### 网站改版", "- 方案 \\#1", "- 评审",
      "", "### 其他", "- 买菜", "", "## 推迟的事", "- 报销（共 4 次）", "",
    ].join("\n"));
    expect(weeklyReport(review, "en")).toContain("- 报销 (4×)");
  });
});

describe("a task that keeps being put off", () => {
  const task = (deferrals?: number, extra: Partial<Task> = {}) => ({ id: "t", title: "报销", status: "todo", timezone: "Asia/Shanghai", scheduledDate: "2026-12-24", deferrals, ...extra }) as Task;
  it("is one from the third time on, as long as it is open", () => {
    expect([undefined, 1, 2, 3, 7].map((count) => isStuck(task(count)))).toEqual([false, false, false, true, true]);
    expect(isStuck(task(5, { status: "done" }))).toBe(false);
    expect(postponeMessage(task(2), { date: "2026-12-25" }, "2026-12-24", "zh-CN")).toBe("已推迟到明天");
  });
  it("offers ways out that make sense for it", () => {
    const html = (value: Task, language: string) => renderToStaticMarkup(createElement(RethinkDialog, { task: value, language, disabled: false, onChoose: vi.fn(), onCancel: vi.fn() }));
    expect(html(task(4), "zh-CN")).toMatch(/已经推迟 4 次了.*拆成几小步.*定一个时间.*先不定日期.*不做了/);
    expect(html(task(4, { seriesId: "s" }), "zh-CN")).not.toContain("先不定日期");
    expect(html(task(4, { scheduledDate: null, dueDate: "2026-12-24" }), "en")).not.toContain("No date for now");
  });
});
