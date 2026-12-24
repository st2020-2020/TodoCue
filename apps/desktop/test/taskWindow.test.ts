import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { expect, it, vi } from "vitest";
import type { Task } from "@todocue/shared";
import { scroller, TaskWindow } from "../src/TaskWindow.js";

function rows(count: number, dragging = false, list: { before?: number; total?: number } = {}) {
  const tasks = Array.from({ length: count }, (_, index) => ({ id: String(index), title: `Task ${index}` } as Task));
  return renderToStaticMarkup(createElement(TaskWindow, {
    tasks, dragging, ...list, renderTask: task => createElement("button", { key: task.id }, task.title),
  }));
}

it("keeps small groups intact and limits the initial render of a long group", () => {
  expect(rows(0)).toBe("");
  expect(rows(48).match(/<button>/g)).toHaveLength(48);
  const long = rows(1000);
  expect(long.match(/<button>/g)).toHaveLength(12);
  expect(long).toContain("Task 11");
  expect(long).not.toContain("Task 12");
  expect(long).toContain("height:504px");
  expect(rows(1000, false, { before: 30, total: 1030 })).not.toContain("<button>");
});

it("draws as many rows at once as a taller window shows", () => {
  vi.stubGlobal("innerHeight", 1300);
  try {
    expect(rows(1000).match(/<button>/g)).toHaveLength(24);
  } finally {
    vi.unstubAllGlobals();
  }
});

it("exposes all drop targets while dragging", () => {
  expect(rows(101, true).match(/<button>/g)).toHaveLength(101);
});

it("counts many small groups as one long list", () => {
  const groups = Array.from({ length: 20 }, (_, index) => rows(13, false, { before: index * 13, total: 260 }).match(/<button>/g)?.length ?? 0);
  expect(groups[0]).toBe(12);
  expect(groups.slice(1).every((count) => count === 0)).toBe(true);
});

it("watches the element that scrolls, not the tile around the rows", () => {
  const asked: string[] = [];
  const inside = (found: string[]) => ({ closest: (name: string) => (asked.push(name), found.includes(name) ? name : null) }) as unknown as Element;
  expect(scroller(inside([".list-scroll", ".task-list"]))).toBe(".list-scroll");
  expect(scroller(inside([".task-list"]))).toBe(".task-list");
});
