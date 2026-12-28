import { createElement, Suspense } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it, vi } from "vitest";
import type { Board } from "@todocue/client";
import { isTool, Toolbox, toolLabel, type ToolId } from "../src/Toolbox.js";

vi.mock("../src/platform.js", async (original) => ({ ...(await original<typeof import("../src/platform.js")>()), platform: "windows" }));

const html = (tool: ToolId, language: "zh-CN" | "en" = "zh-CN") => renderToStaticMarkup(createElement(Suspense, { fallback: "…" }, createElement(Toolbox, {
  tool, language, board: { all: [] } as unknown as Board, refresh: vi.fn(), openTask: vi.fn(), startFocus: vi.fn(), onTool: vi.fn(), onRethink: vi.fn(), initialText: "", onDone: vi.fn(),
})));

describe("the workspace", () => {
  it("opens on six doors, and leaves the rest to search and settings", () => {
    const page = html("tools");
    const names = [...page.matchAll(/role="option"[^>]*>.*?<span>(.*?)<small>/g)].map((match) => match[1]);
    expect(names).toEqual(["智能录入", "收件箱", "专注计时", "计划与回顾", "步骤与资料", "AI 与命令行改动"]);
    expect(page).not.toContain("Outlook");
    expect(html("tools", "en")).toContain("Plan &amp; review");
  });

  it("switches between the sides of one thing at the top of its pages", () => {
    const tabs = (tool: ToolId) => [...html(tool).matchAll(/role="tab" aria-selected="(\w+)"[^>]*>(.*?)</g)].map((match) => `${match[2]}${match[1] === "true" ? "*" : ""}`);
    expect(tabs("reminders")).toEqual(["暂存", "提醒*", "批量"]);
    expect(tabs("review")).toEqual(["今天", "这一周*"]);
    expect(tabs("workflow")).toEqual(["步骤与模板", "链接与等待*"]);
    for (const alone of ["focus", "capture", "policy", "updates"] as const) expect(tabs(alone)).toEqual([]);
  });

  it("still knows every page by its address", () => {
    for (const tool of ["capture", "reminders", "inbox", "focus", "planner", "review", "batch", "checklists", "workflow", "outlook", "policy", "protection", "activity", "updates"]) {
      expect(isTool(tool), tool).toBe(true);
      expect(toolLabel(tool as ToolId, "zh-CN")).not.toBe("");
    }
  });
});
