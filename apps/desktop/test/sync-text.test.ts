import { describe, expect, it } from "vitest";
import type { SyncSnapshot } from "@todocue/shared";
import { ago, deviceNote, syncMood, syncProblem, syncTitle } from "../src/syncText.js";

const now = new Date(2027, 0, 13, 15, 0).getTime(), at = (minutes: number) => new Date(now - minutes * 60_000).toISOString();
const device = { id: "a", name: "办公室", at: at(8), self: false, clockAhead: false };
const sync: SyncSnapshot = { kind: "folder", place: "D:\\OneDrive\\TodoCue", user: null, working: false, lastAt: at(0), error: null, devices: [{ ...device, id: "me", self: true }, device], waitingFiles: 0, suggestions: [] };

describe("what the sync page says", () => {
  it("tells how it is going", () => {
    expect([syncMood(sync), syncTitle(sync, "zh-CN")]).toEqual(["well", "2 台电脑已同步"]);
    expect(syncMood({ ...sync, devices: sync.devices.slice(0, 1) })).toBe("alone");
    expect(syncMood({ ...sync, working: true })).toBe("working");
    // A failure stays on screen while it is tried again, instead of flickering.
    expect(syncMood({ ...sync, working: true, error: { code: "offline", detail: "" } })).toBe("failed");
    expect(syncTitle(sync, "en")).toBe("2 computers in sync");
  });
  it("says what to do about a problem, and passes on what it does not know", () => {
    expect(syncProblem("auth", "HTTP 401", "zh-CN")).toContain("应用密码");
    expect(syncProblem("address", "", "en")).toContain("https://");
    expect(syncProblem("other", "HTTP 503", "zh-CN")).toContain("HTTP 503");
  });
  it("counts back in words", () => {
    expect([0, 8, 59].map((minutes) => ago(at(minutes), "zh-CN", now))).toEqual(["刚刚", "8 分钟前", "59 分钟前"]);
    expect(ago(at(120), "zh-CN", now)).toMatch(/^今天 /);
    expect(ago(at(60 * 40), "zh-CN", now)).toMatch(/^1月11日/);
    expect(deviceNote(device, "zh-CN", now)).toBe("8 分钟前有改动");
    expect(deviceNote({ ...device, clockAhead: true }, "zh-CN", now)).toContain("校准");
    expect(deviceNote({ ...device, self: true }, "zh-CN", now)).toBe("这台电脑");
  });
});
