import { describe, expect, it } from "vitest";
import { createMotionJudge, createMotionLoad, stutters } from "../src/motionLoad.js";

const memory = () => {
  const map = new Map<string, string>();
  return { getItem: (key: string) => map.get(key) ?? null, setItem: (key: string, value: string) => void map.set(key, value), removeItem: (key: string) => void map.delete(key) };
};
const repeat = (gap: number, times: number) => Array.from({ length: times }, () => gap);

describe("noticing dropped frames", () => {
  it("accepts a steady 60 Hz, a steady 30 Hz and a short hitch", () => {
    expect(stutters(repeat(16.7, 21))).toBe(false);
    expect(stutters(repeat(33.4, 11))).toBe(false);
    expect(stutters([33, ...repeat(16.7, 14), 90])).toBe(false);
    expect(stutters([])).toBe(false);
  });
  it("sees a movement that keeps missing frames", () => {
    expect(stutters(repeat(70, 5))).toBe(true);
    expect(stutters([...repeat(16.7, 6), 60, 58, 90])).toBe(true);
    expect(stutters([784])).toBe(true);
  });
  it("needs four broken movements out of the last six", () => {
    const judge = createMotionJudge();
    expect([true, true, false, true, false, false, true, true].map(judge)).toEqual(repeat(0, 8).map(() => false));
    expect(judge(true)).toBe(true);
    expect(judge(true)).toBe(false);
  });
});

describe("the animation setting", () => {
  it("simplifies on its own for two weeks, then tries again", () => {
    let now = 1_000_000;
    const load = createMotionLoad(memory(), () => now);
    let told = 0;
    load.subscribe(() => told++);
    expect(load.isLite()).toBe(false);
    load.foundSlow();
    expect([load.isLite(), told]).toEqual([true, 1]);
    now += 14 * 86_400_000;
    load.refresh();
    expect([load.isLite(), told]).toEqual([false, 2]);
  });
  it("does what the person chose, whatever was measured", () => {
    const storage = memory();
    const load = createMotionLoad(storage, () => 5);
    load.foundSlow();
    load.choose("full");
    expect(load.isLite()).toBe(false);
    load.foundSlow();
    expect(load.isLite()).toBe(false);
    load.choose("lite");
    expect(load.isLite()).toBe(true);
    load.choose("auto");
    expect([load.choice(), load.isLite()]).toEqual(["auto", false]);
    storage.setItem("todocue.motion", "nonsense");
    expect(load.choice()).toBe("auto");
  });
});
