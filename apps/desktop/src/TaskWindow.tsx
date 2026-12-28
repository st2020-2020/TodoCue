import { useEffect, useRef, useState, type ReactElement } from "react";
import { AnimatePresence } from "motion/react";
import type { Task } from "@todocue/shared";

const blockSize = 12;
/** Up to here a list is one piece, which can close ranks when a row leaves. */
const onePiece = 48;
/** Rows that fill the window. Only these are drawn with the page; what lies below follows in the
 *  next frames, so opening a long list costs no more than a short one. */
const atOnce = () => Math.max(blockSize, ((globalThis.innerHeight ?? 0) - 200) / 48);

interface TaskWindowProps {
  tasks: Task[];
  dragging?: boolean;
  renderTask: (task: Task) => ReactElement;
  /** Rows of other groups above this one, and in the whole list. Many small groups are as long as
   *  one large one, so what is drawn first is decided for the list, not for each group. */
  before?: number;
  total?: number;
}

/** What scrolls the rows. With anything else as the root every row counts as on screen. */
export function scroller(element: Element) {
  return element.closest(".list-scroll") ?? element.closest(".task-list");
}

function TaskBlock({ tasks, dragging, renderTask, first, alone }: TaskWindowProps & { first: boolean; alone: boolean }) {
  const container = useRef<HTMLDivElement>(null);
  const measured = useRef(0);
  const [nearby, setNearby] = useState(first);
  const [focused, setFocused] = useState(false);
  const visible = nearby || dragging || focused;
  useEffect(() => {
    const element = container.current;
    if (!element) return;
    if (typeof IntersectionObserver === "undefined") {
      setNearby(true);
      return;
    }
    const observer = new IntersectionObserver(([entry]) => {
      if (!entry) return;
      if (!entry.isIntersecting && element.childElementCount) {
        measured.current = element.offsetHeight / tasks.length;
      }
      setNearby(entry.isIntersecting);
    }, { root: scroller(element), rootMargin: "480px 0px" });
    observer.observe(element);
    return () => observer.disconnect();
  }, [tasks.length]);
  return (
    <div
      ref={container}
      onFocus={() => setFocused(true)}
      onBlur={event => {
        if (!event.currentTarget.contains(event.relatedTarget)) setFocused(false);
      }}
      style={visible ? undefined : { height: (measured.current || 42) * tasks.length }}
    >
      {/* A group in one piece can close ranks when a row leaves; in several, rows change blocks. */}
      {visible && (alone ? <AnimatePresence initial={false} mode="popLayout">{tasks.map(renderTask)}</AnimatePresence> : tasks.map(renderTask))}
    </div>
  );
}

export function TaskWindow({ tasks, dragging, renderTask, before = 0, total = tasks.length }: TaskWindowProps) {
  if (total <= onePiece) {
    return <AnimatePresence initial={false} mode="popLayout">{tasks.map(renderTask)}</AnimatePresence>;
  }
  const drawn = atOnce();
  return Array.from({ length: Math.ceil(tasks.length / blockSize) }, (_, index) => (
    <TaskBlock
      key={index}
      first={before + index * blockSize < drawn}
      alone={tasks.length <= blockSize}
      tasks={tasks.slice(index * blockSize, (index + 1) * blockSize)}
      dragging={dragging}
      renderTask={renderTask}
    />
  ));
}
