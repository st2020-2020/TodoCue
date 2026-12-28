import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it, vi } from "vitest";
import { invoke, isTauri } from "@tauri-apps/api/core";
import type { Board } from "@todocue/client";
import { RUNTIME_VERSION } from "@todocue/shared";
import { problem, Updates } from "../src/Updates.js";

vi.mock("../src/platform.js", () => ({ platform: "windows" }));
vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn(), isTauri: vi.fn() }));
vi.mock("@tauri-apps/api/event", () => ({ listen: vi.fn(async () => () => {}) }));

function render(language: "en" | "zh-CN", desktop: boolean) {
  vi.mocked(isTauri).mockReturnValue(desktop);
  return renderToStaticMarkup(createElement(Updates, {
    language, board: {} as Board, refresh: vi.fn(), openTask: vi.fn(), startFocus: vi.fn(),
  }));
}

describe("Windows updates", () => {
  it("explains a failed update in words, never with a code", () => {
    for (const why of ["checksum", "disk", "backup", "installer", "unavailable", "busy", undefined]) {
      expect(problem(why, "zh-CN")).toMatch(/[\u4e00-\u9fff].*。$/);
      expect(problem(why, "en")).toMatch(/\.$/);
    }
    expect(problem("checksum", "zh-CN")).toContain("已经删掉了");
  });

  it("shows the installed version, explicit check and recovery without contacting GitHub on render", () => {
    const markup = render("en", true);
    expect(markup).toContain(`TodoCue ${RUNTIME_VERSION}`);
    expect(markup).toContain("Check for updates");
    expect(markup).toContain("unsigned");
    expect(markup).toContain("SHA256SUMS");
    expect(markup).toContain("pre-update backup");
    expect(markup).not.toContain("href=");
    const chinese = render("zh-CN", true);
    expect(chinese).toContain("检查更新");
    expect(chinese).toContain("完整离线包");
    expect(chinese).toContain("保留数据");
    expect(invoke).not.toHaveBeenCalled();
  });

  it("only displays the official address outside Tauri", () => {
    const markup = render("zh-CN", false);
    expect(markup).toContain("https://github.com/st2020-2020/TodoCue/releases");
    expect(markup).not.toContain("<button");
    expect(invoke).not.toHaveBeenCalled();
  });
});
