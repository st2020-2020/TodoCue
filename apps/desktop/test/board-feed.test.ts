import { describe, expect, it } from "vitest";
import { isStarting, retryDelay, shownConnection, usableSnapshot } from "../src/boardFeed.js";

const board = {
  context: { today: "2026-12-23", timezone: "Asia/Shanghai" }, ordering: { revision: 1 },
  today: { items: [], completed: [] }, next: {}, all: [],
};

describe("board feed", () => {
  it("opens on the saved board only while it is still that day in the task timezone", () => {
    expect(usableSnapshot(board, new Date("2026-12-23T15:59:00Z"))).toBe(board);
    expect(usableSnapshot(board, new Date("2026-12-23T16:01:00Z"))).toBeNull();
  });

  it("ignores a missing or partial saved board", () => {
    for (const value of [null, undefined, {}, { ...board, all: undefined }, { ...board, context: { today: "2026-12-23", timezone: "No/Where" } }])
      expect(usableSnapshot(value, new Date("2026-12-23T04:00:00Z"))).toBeNull();
  });

  it("asks again soon, then less often", () => {
    expect([1, 2, 3, 4, 5, 20].map(retryDelay)).toEqual([2000, 4000, 8000, 16000, 30000, 30000]);
  });

  it("tells a start in progress from a failure", () => {
    expect(isStarting({ online: false })).toBe(true);
    expect(isStarting({ online: false, message: "Runtime disconnected" })).toBe(false);
    expect(isStarting({ online: true })).toBe(false);
  });

  it("never says connected when no current board can be loaded", () => {
    const online = { online: true };
    expect(shownConnection(online, "timed out", false)).toMatchObject({ online: false, message: "timed out" });
    expect(shownConnection(online, "timed out", true)).toBe(online);
    expect(shownConnection(online, null, false)).toBe(online);
  });
});
