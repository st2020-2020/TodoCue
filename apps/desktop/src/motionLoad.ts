/**
 * How much the interface moves. On "auto" it watches its own movements: when most of the recent ones
 * dropped frames, this computer gets the short fades that "reduce motion" uses, for two weeks, and is
 * then given another chance. Kept in localStorage, which the panel and the edge bar share.
 */
export type MotionChoice = "auto" | "full" | "lite";
export const MOTION_CHOICES: readonly MotionChoice[] = ["auto", "full", "lite"];

const CHOICE_KEY = "todocue.motion";
const SLOW_KEY = "todocue.motionSlow";
const TRY_AGAIN_MS = 14 * 86_400_000;
/** Longer than two frames at 60 Hz, and than one at 30 Hz: a 30 Hz screen is slow but even. */
const LONG_GAP_MS = 42;
const WATCH_MS = 350;
/** Loading is allowed to stutter; only what comes after it says something about the computer. */
const SETTLED_MS = 4000;

/**
 * Whether one movement, given as the gaps between its frames, looked broken: for two fifths of its
 * time the picture stood still. Many short stalls and one that swallows the whole movement both count.
 */
export function stutters(gaps: readonly number[]): boolean {
  const sum = (list: readonly number[]) => list.reduce((total, gap) => total + gap, 0);
  return sum(gaps.filter((gap) => gap > LONG_GAP_MS)) >= 0.4 * sum(gaps) && gaps.length > 0;
}

/** Four broken movements out of the last six. */
export function createMotionJudge() {
  let recent: boolean[] = [];
  return (broken: boolean): boolean => {
    recent = [...recent, broken].slice(-6);
    const slow = recent.filter(Boolean).length >= 4;
    if (slow) recent = [];
    return slow;
  };
}

type Store = Pick<Storage, "getItem" | "setItem" | "removeItem">;
export function createMotionLoad(storage: Store, now: () => number = Date.now) {
  const listeners = new Set<() => void>();
  let lite = false;
  const choice = (): MotionChoice => {
    const saved = storage.getItem(CHOICE_KEY) as MotionChoice;
    return MOTION_CHOICES.includes(saved) ? saved : "auto";
  };
  const slow = () => {
    const age = now() - Number(storage.getItem(SLOW_KEY) ?? NaN);
    return age >= 0 && age < TRY_AGAIN_MS;
  };
  /** Read again: another window may have changed it. */
  const refresh = () => {
    const next = choice() === "lite" || (choice() === "auto" && slow());
    if (next === lite) return;
    lite = next;
    for (const listener of listeners) listener();
  };
  refresh();
  return {
    choice,
    isLite: () => lite,
    subscribe(listener: () => void) {
      listeners.add(listener);
      return () => void listeners.delete(listener);
    },
    refresh,
    choose(next: MotionChoice) {
      storage.setItem(CHOICE_KEY, next);
      // Choosing "auto" again is asking for another look.
      storage.removeItem(SLOW_KEY);
      refresh();
    },
    foundSlow() {
      storage.setItem(SLOW_KEY, String(now()));
      refresh();
    },
  };
}

const memory = new Map<string, string>();
const storage: Store = typeof localStorage === "undefined"
  ? { getItem: (key) => memory.get(key) ?? null, setItem: (key, value) => void memory.set(key, value), removeItem: (key) => void memory.delete(key) }
  : localStorage;
export const motionLoad = createMotionLoad(storage);

/** Once per window, before the first render. */
export function installMotionLoad(root: HTMLElement = document.documentElement) {
  const show = () => { root.dataset.motion = motionLoad.isLite() ? "lite" : "full"; };
  show();
  motionLoad.subscribe(show);
  window.addEventListener("storage", (event) => {
    if (event.key === CHOICE_KEY || event.key === SLOW_KEY) motionLoad.refresh();
  });
}

const judge = createMotionJudge();
let watching = false;
/** Call when something starts to move: a page, the panel, the edge bar. */
export function watchMovement() {
  if (watching || document.hidden || motionLoad.choice() !== "auto" || motionLoad.isLite() || performance.now() < SETTLED_MS) return;
  watching = true;
  const gaps: number[] = [];
  let last = 0, first = 0;
  const frame = (at: number) => {
    if (last) gaps.push(at - last);
    else first = at;
    last = at;
    if (at - first < WATCH_MS) return void requestAnimationFrame(frame);
    watching = false;
    if (!document.hidden && judge(stutters(gaps))) motionLoad.foundSlow();
  };
  requestAnimationFrame(frame);
}
