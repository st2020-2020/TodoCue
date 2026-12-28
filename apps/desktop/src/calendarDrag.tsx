import { useEffect, useRef, useState, type PointerEvent as ReactPointerEvent, type RefObject } from "react";
import { createPortal } from "react-dom";
import type { Task } from "@todocue/shared";

/**
 * Carrying a task to another day on the calendar. Days are any element with `data-day`; one with
 * `data-turn` ("-1" or "1") turns the page while the task is held over it. The card under the
 * pointer is moved by hand, one write per frame: a render for every pointer move is what stutters.
 */

const THRESHOLD = 6;
const TURN_AFTER_MS = 550;
const TURN_AGAIN_MS = 800;
const LAND_MS = 200;

/** Where a held task may go: a day that has not passed, and not the one it is on. */
export function dropDay(day: string | undefined, from: string | null, today: string): string | null {
  return day && day >= today && day !== from ? day : null;
}

export interface DayDrag {
  task: Task;
  /** The day under the pointer, when the task may go there. */
  over: string | null;
}

export function useDayDrag({ enabled, today, reduced, onDrop, onTurn }: {
  enabled: boolean;
  today: string;
  reduced: boolean;
  onDrop: (task: Task, day: string) => void;
  onTurn: (direction: 1 | -1) => void;
}): { drag: DayDrag | null; card: RefObject<HTMLDivElement | null>; begin: (task: Task, from: string | null, event: ReactPointerEvent) => void } {
  const [drag, setDrag] = useState<DayDrag | null>(null);
  const card = useRef<HTMLDivElement>(null);
  const stop = useRef<() => void>(() => {});
  // A page turned halfway through a drag re-renders the owner; the drag must see the new functions.
  const latest = useRef({ onDrop, onTurn, today });
  latest.current = { onDrop, onTurn, today };
  useEffect(() => () => stop.current(), []);
  useEffect(() => { if (!enabled) stop.current(); }, [enabled]);

  function begin(task: Task, from: string | null, event: ReactPointerEvent) {
    if (!enabled || event.button !== 0 || event.pointerType === "touch" || (event.target as Element).closest(".check, input, a")) return;
    const startX = event.clientX, startY = event.clientY;
    let x = startX, y = startY, frame = 0, active = false, over: string | null = null, turning = 0, timer = 0;

    const paint = () => {
      frame = 0;
      if (card.current) card.current.style.transform = `translate3d(${x}px, ${y}px, 0) translate(-50%, -120%)`;
    };
    const turn = (direction: 1 | -1) => {
      latest.current.onTurn(direction);
      timer = window.setTimeout(turn, TURN_AGAIN_MS, direction);
    };
    const move = (event: PointerEvent) => {
      x = event.clientX;
      y = event.clientY;
      if (!active) {
        if (Math.hypot(x - startX, y - startY) < THRESHOLD) return;
        active = true;
        document.body.dataset.dragging = "true";
        getSelection()?.removeAllRanges();
        setDrag({ task, over: null });
      }
      frame ||= requestAnimationFrame(paint);
      const under = document.elementFromPoint(x, y);
      const day = dropDay(under?.closest<HTMLElement>("[data-day]")?.dataset.day, from, latest.current.today);
      if (day !== over) {
        over = day;
        setDrag({ task, over });
      }
      const direction = Number(under?.closest<HTMLElement>("[data-turn]")?.dataset.turn ?? 0);
      if (direction !== turning) {
        clearTimeout(timer);
        turning = direction;
        if (direction) timer = window.setTimeout(turn, TURN_AFTER_MS, direction as 1 | -1);
      }
    };
    const finish = () => {
      window.removeEventListener("pointermove", move);
      window.removeEventListener("pointerup", up);
      window.removeEventListener("pointercancel", finish);
      window.removeEventListener("blur", finish);
      window.removeEventListener("keydown", key, true);
      clearTimeout(timer);
      cancelAnimationFrame(frame);
      stop.current = () => {};
      delete document.body.dataset.dragging;
      setDrag(null);
    };
    const key = (event: KeyboardEvent) => {
      if (event.key !== "Escape") return;
      event.preventDefault();
      event.stopPropagation();
      swallowClick();
      finish();
    };
    const up = () => {
      if (!active) return finish();
      swallowClick();
      const day = over;
      const target = day && document.querySelector<HTMLElement>(`.month-days [data-day="${day}"]`);
      if (day) latest.current.onDrop(task, day);
      const box = target ? target.getBoundingClientRect() : null;
      const element = card.current;
      if (!element || reduced) return finish();
      // Into the day it was dropped on; back to where it came from when it was not dropped on one.
      const [toX, toY] = box ? [box.left + box.width / 2, box.top + box.height / 2] : [startX, startY];
      const end = `translate3d(${toX}px, ${toY}px, 0) translate(-50%, -50%) scale(${box ? 0.2 : 0.9})`;
      window.removeEventListener("pointermove", move);
      const landing = element.animate([{ transform: element.style.transform, opacity: 1 }, { transform: end, opacity: 0 }],
        { duration: LAND_MS, easing: "cubic-bezier(0.3, 0, 0.2, 1)", fill: "forwards" });
      landing.finished.then(finish, finish);
    };
    stop.current = finish;
    window.addEventListener("pointermove", move);
    window.addEventListener("pointerup", up);
    window.addEventListener("pointercancel", finish);
    window.addEventListener("blur", finish);
    window.addEventListener("keydown", key, true);
  }
  return { drag, card, begin };
}

/** The release that ends a drag is also a click on whatever is under it. */
function swallowClick() {
  const swallow = (event: MouseEvent) => { event.preventDefault(); event.stopPropagation(); };
  window.addEventListener("click", swallow, { capture: true, once: true });
  setTimeout(() => window.removeEventListener("click", swallow, true), 0);
}

export function DayDragCard({ drag, card, label }: { drag: DayDrag; card: RefObject<HTMLDivElement | null>; label: string }) {
  // Outside the page, whose own sliding would carry a fixed element along.
  return createPortal(
    <div className="day-drag" ref={card} aria-hidden="true">
      <span>{drag.task.title}</span>
      <b className={drag.over ? "is-ready" : ""}>{label}</b>
    </div>,
    document.querySelector("main") ?? document.body,
  );
}
