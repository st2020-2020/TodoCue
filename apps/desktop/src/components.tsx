import { useReducedMotion } from "./useReducedMotion.js";
import { memo, useEffect, useRef, useState, type ReactNode, type Ref } from "react";
import { AnimatePresence, animate, motion, useMotionValue, useMotionValueEvent } from "motion/react";
import type { Task } from "@todocue/shared";
import { motionTokens } from "./tokens.js";
import { pulse as pulseRing } from "./motionKit.js";
import { Icon } from "./icons.js";
import { clockTime, dateOf } from "./dates.js";
import { priorityLabel, TaskMetadata } from "./metadata.js";
import { menuTriggers, type MenuAnchor } from "./ContextMenu.js";
import { platform } from "./platform.js";
import { Tick } from "./Tick.js";

export function Mark() {
  // A task's ring, open where the cue sits, with the tick inside.
  if (platform === "windows") return (
    <svg className="mark" viewBox="0 0 32 32" aria-hidden="true">
      <defs><linearGradient id="mark-tile" x1="0" y1="0" x2="1" y2="1"><stop stopColor="#3f7bff" /><stop offset="1" stopColor="#16b3c4" /></linearGradient></defs>
      <rect width="32" height="32" rx="9" fill="url(#mark-tile)" />
      <path d="M17.2 7.6a8.7 8.7 0 1 0 7.3 7.5M12 16.4l3.2 3.2 5-5.6" fill="none" stroke="#fff" strokeWidth="2.6" strokeLinecap="round" strokeLinejoin="round" />
      <circle cx="23.3" cy="9" r="3" fill="#ffd15c" />
    </svg>
  );
  return (
    <svg viewBox="0 0 20 20" aria-hidden="true">
      <path
        d="M16.56 16.16 A9 9 0 1 1 16.56 3.84"
        fill="none"
        stroke="currentColor"
        strokeWidth="2.4"
        strokeLinecap="round"
      />
      <circle cx="17" cy="10" r="2" fill="currentColor" />
    </svg>
  );
}
export function Numeral({ value }: { value: number }) {
  const previous = useRef(value);
  const direction = value >= previous.current ? 1 : -1;
  useEffect(() => { previous.current = value; }, [value]);
  return <Rolling text={String(value)} direction={direction} />;
}
/** Characters roll vertically like numericText; tabular figures keep the columns still on any font. */
export function Rolling({ text, direction, className = "" }: { text: string; direction: number; className?: string }) {
  const reduced = useReducedMotion();
  return (
    <span className={`numeral ${className}`}>
      <span className="sr-only">{text}</span>
      {text.split("").map((digit, index) => (
        <span className="numeral-digit" aria-hidden="true" key={text.length - index}>
          <AnimatePresence initial={false} custom={direction}>
            <motion.span key={digit} custom={direction}
              variants={{
                enter: (direction: number) => ({ y: reduced ? 0 : `${direction * 45}%`, opacity: 0 }),
                exit: (direction: number) => ({ y: reduced ? 0 : `${-direction * 45}%`, opacity: 0 }),
              }}
              initial="enter" animate={{ y: 0, opacity: 1 }} exit="exit"
              transition={reduced ? { duration: 0.12 } : motionTokens.settle}
            >{digit}</motion.span>
          </AnimatePresence>
        </span>
      ))}
    </span>
  );
}
export function Gauge({
  completed,
  total,
  showsLabel = true,
  diameter = 84,
  ready = true,
}: {
  completed: number;
  total: number;
  showsLabel?: boolean;
  diameter?: number;
  ready?: boolean;
}) {
  const reduced = useReducedMotion();
  const previous = useRef<number | null>(ready ? completed : null);
  const [pulse, setPulse] = useState(0);
  useEffect(() => {
    if (!ready) { previous.current = null; return; }
    if (previous.current !== null && completed === previous.current + 1) setPulse((value) => value + 1);
    previous.current = completed;
  }, [completed, ready]);
  const progress = Math.min(1, completed / Math.max(total, 1));
  const shownCompleted = useRef(completed);
  const labelDirection = completed >= shownCompleted.current ? 1 : -1;
  useEffect(() => { shownCompleted.current = completed; }, [completed]);
  const progressValue = useMotionValue(progress);
  const [shownProgress, setShownProgress] = useState(progress);
  useMotionValueEvent(progressValue, "change", setShownProgress);
  useEffect(() => {
    if (reduced || !ready) { progressValue.set(progress); return; }
    const playback = animate(progressValue, progress, motionTokens.settle);
    return () => playback.stop();
  }, [progress, reduced, ready, progressValue]);
  const faceProgress = Math.max(0, Math.min(1, shownProgress));
  const center = diameter / 2;
  const radius = center - 4;
  const dots = Math.max(24, Math.floor(diameter / 2.3));
  return (
    <svg
      viewBox={`0 0 ${diameter} ${diameter}`}
      style={{ width: diameter, height: diameter }}
      className="gauge"
      role="img"
      aria-label={`${completed}/${total}`}
    >
      {Array.from({ length: dots }, (_, i) => {
        const angle = (i / dots) * Math.PI * 2 - Math.PI / 2;
        return (
          <circle
            key={i}
            cx={center + Math.cos(angle) * radius}
            cy={center + Math.sin(angle) * radius}
            r={i / dots < faceProgress ? 1.5 : 1.1}
            fill={i / dots < faceProgress ? "#F26A2E" : "var(--muted)"}
            opacity={i / dots < faceProgress ? 1 : 0.55}
          />
        );
      })}
      <circle
        cx={center}
        cy={center}
        r={Math.max(0, radius - 8)}
        fill="none"
        stroke="currentColor"
        strokeWidth=".5"
        opacity=".07"
      />
      {faceProgress > 0 && (
        <circle
          className="gauge-tip"
          cx={center + radius * Math.sin(faceProgress * 2 * Math.PI)}
          cy={center - radius * Math.cos(faceProgress * 2 * Math.PI)}
          r="3"
          fill="#F26A2E"
        />
      )}
      {pulse > 0 && !reduced && (
        <motion.circle
          key={pulse}
          cx={center + radius * Math.sin(progress * 2 * Math.PI)}
          cy={center - radius * Math.cos(progress * 2 * Math.PI)}
          r="3"
          fill="none"
          stroke="#F26A2E"
          initial={{ r: pulseRing.from, opacity: pulseRing.opacity }}
          animate={{ r: pulseRing.to, opacity: 0 }}
          transition={{ duration: pulseRing.duration, ease: "linear" }}
        />
      )}
      {showsLabel && (
        <foreignObject x="0" y="0" width={diameter} height={diameter}>
          <div className="gauge-label" style={{ fontSize: diameter * 0.16, paddingTop: diameter * 0.04 }}>
            <Rolling text={total ? `${completed}/${total}` : "0"} direction={labelDirection} />
          </div>
        </foreignObject>
      )}
    </svg>
  );
}
/**
 * One task. Rows are remembered: a row is drawn again only when something it shows has changed, so
 * opening a page, saving or typing in the search field does not redraw every row on screen. The
 * runtime raises a task's version with every change to it.
 */
export const TaskRow = memo(TaskRowView, (before, after) => {
  const { task: old, ...rest } = before;
  const { task, ...next } = after;
  return old.id === task.id && old.version === task.version && old.status === task.status && old.updatedAt === task.updatedAt
    && (Object.keys({ ...rest, ...next }) as (keyof typeof rest)[]).every((key) => rest[key] === next[key]);
});
function TaskRowView({
  ref,
  task,
  disabled,
  onComplete,
  onOpen,
  completingExternal = false,
  group,
  onDrag,
  dragging = false,
  showProject = true,
  compactToday = false,
  markPriority = true,
  today,
  trailingActions,
  onMenu,
  day,
}: {
  /** The day whose heading the row stands under, so it need not repeat it. */
  day?: string;
  /** Only there to draw the row again: the interface language, and the minute for today's times. */
  language?: string;
  minute?: number;
  /** Opens the row's context menu (right-click, long-press, ContextMenu key, Shift+F10). */
  onMenu?: (task: Task, anchor: MenuAnchor) => void;
  /** Forwarded so AnimatePresence popLayout can lift a leaving row out of the flow. */
  ref?: Ref<HTMLDivElement>;
  trailingActions?: ReactNode;
  dragging?: boolean;
  showProject?: boolean;
  compactToday?: boolean;
  markPriority?: boolean;
  today?: string;
  group?: string;
  onDrag?: (
    task: Task,
    event: import("react").PointerEvent<HTMLButtonElement>,
  ) => void;
  completingExternal?: boolean;
  task: Task;
  disabled: boolean;
  onComplete: (task: Task) => Promise<unknown>;
  onOpen: (task: Task) => void;
}) {
  const [completing, setCompleting] = useState(false);
  const reduced = useReducedMotion();
  useEffect(() => {
    if (task.status === "todo") setCompleting(false);
  }, [task.status, task.version]);
  async function finish() {
    if (completing || completingExternal || disabled) return;
    setCompleting(true);
    let success = false;
    try {
      await new Promise((resolve) => setTimeout(resolve, reduced ? 120 : 420));
      const result = await onComplete(task);
      success = result !== false;
    } catch {
      success = false;
    } finally {
      if (!success) setCompleting(false);
    }
  }
  const time =
    task.scheduledAt && dateOf(task.scheduledAt, task.timezone) === (day ?? today)
      ? clockTime(task.scheduledAt, task.timezone, document.documentElement.lang)
      : null;
  // Today's time that has gone by (the task is still open): the time steps back, the row stays.
  const passed = !!time && task.status === "todo" && Date.parse(task.scheduledAt!) < Date.now();
  return (
    <motion.div
      ref={ref}
      data-task-id={task.id}
      data-priority={task.priority}
      data-group={group}
      {...(onMenu ? menuTriggers((anchor) => onMenu(task, anchor)) : {})}
      layout={!reduced}
      className={`task-row ${completing || completingExternal ? "completing" : ""} ${dragging ? "drag-placeholder" : ""} ${task.status === "done" ? "is-completed" : ""}`}
      // A row arrives from 6pt above and leaves 6% smaller towards its leading edge while the
      // neighbours close ranks (critically damped, so the list never wobbles).
      initial={{ opacity: 0, y: reduced ? 0 : -6 }}
      animate={{ opacity: 1, y: 0 }}
      // On Windows a card that leaves is gone before the next one takes its place.
      exit={platform === "windows" ? { opacity: 0, transition: { duration: 0.09, ease: "easeOut" } } : { opacity: 0, scale: reduced ? 1 : 0.94 }}
      style={{ originX: 0 }}
      // While a row is being dragged the others yield on a short 0.2s curve (Theme.dragShift).
      transition={reduced ? { duration: 0.12 } : document.body.dataset.dragging === "true"
        ? { default: motionTokens.list, layout: { duration: 0.2, ease: [0.25, 0.1, 0.25, 1] } }
        : motionTokens.list}
    >
      {onDrag && (
        <button
          className="drag-handle"
          aria-label={`${document.documentElement.lang === "en" ? "Move" : "拖动"} ${task.title}`}
          title={document.documentElement.lang === "en" ? "Drag to reorder; across groups to change project or date" : "拖动调整执行顺序；跨分组可修改项目或计划日期"}
          disabled={disabled}
          onPointerDown={(event) => onDrag(task, event)}
        >
          <svg viewBox="0 0 10 18" width="10" height="18">
            {[4, 9, 14].flatMap((y) =>
              [3, 7].map((x) => (
                <circle
                  key={`${x}:${y}`}
                  cx={x}
                  cy={y}
                  r="1"
                  fill="currentColor"
                />
              )),
            )}
          </svg>
        </button>
      )}
      <button
        className="check"
        aria-label={`${document.documentElement.lang === "en" ? (task.status === "done" ? "Reopen" : "Complete") : task.status === "done" ? "重新打开" : "完成"} ${task.title}`}
        disabled={disabled || completing || completingExternal}
        onClick={() => void finish()}
      >
        {platform === "windows" ? <Tick /> : <>
        <i className="check-fill" aria-hidden="true" />
        <svg viewBox="0 0 20 20">
          <path
            className="check-mark"
            pathLength={1}
            d="M5 10l3.5 3.5L15 6"
            fill="none"
            stroke="currentColor"
            strokeWidth="2"
            strokeLinecap="round"
            strokeLinejoin="round"
          />
        </svg></>}
      </button>
      <button className="task-text" onClick={() => onOpen(task)}>
        {task.priority !== "none" && <span className="sr-only">{priorityLabel(task.priority, document.documentElement.lang)} </span>}
        <span className="task-title" title={task.title}>
          {task.title}
        </span>
        <TaskMetadata
          task={task}
          language={document.documentElement.lang}
          today={today}
          showProject={showProject}
          compactToday={compactToday}
          markPriority={markPriority}
          omitTodayTime
          day={day}
        />
      </button>
      {trailingActions ? (
        <div className="task-trailing">
          <span className="task-time">{time}</span>
          <div className="task-row-actions">{trailingActions}</div>
        </div>
      ) : time && <span className={`task-time ${passed ? "passed" : ""}`}>
        {platform === "windows" && task.reminderAt === task.scheduledAt && <Icon name="bell" size={12} />}{time}
      </span>}
    </motion.div>
  );
}
