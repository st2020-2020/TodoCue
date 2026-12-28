import { Tick } from "./Tick.js";
import type { Priority, Task } from "@todocue/shared";
import { forwardRef, useEffect, useRef, useState, type ReactNode, type RefObject } from "react";
import { AnimatePresence, motion, useIsPresent } from "motion/react";
import { below, menuTriggers, type MenuAnchor } from "./ContextMenu.js";
import { Icon, type IconName } from "./icons.js";
import { clockTime, dateOf, shiftDate } from "./dates.js";
import { TaskMetadata } from "./metadata.js";
import { motionTokens } from "./tokens.js";

type TaskView = "today" | "upcoming" | "all";

const views = ["today", "upcoming", "all"] as const;

const viewIcons = { today: "sun", upcoming: "calendar", all: "layers" } as const;

/** The three lists, in the title bar: signs, and the name of the one that is showing. */
export function WindowsViews({ view, onView, label, language, reduced = false }: {
  view: TaskView; onView: (view: TaskView) => void; label: (view: TaskView) => string; language: string; reduced?: boolean;
}) {
  // The name fades in when the view changes, not when the title bar appears.
  const opened = useRef(false);
  useEffect(() => { opened.current = true; }, []);
  return (
    <nav className="win-views" aria-label={language === "en" ? "Task views" : "任务视图切换"}>
      {views.map(tab => {
        const here = tab === view;
        return (
          <button type="button" key={tab} aria-current={here ? "page" : undefined} aria-label={label(tab)} title={label(tab)} onClick={() => onView(tab)}>
            {here && <motion.i className="win-views-thumb" style={{ borderRadius: 14 }} layoutId={reduced ? undefined : "win-view"} transition={motionTokens.snap} />}
            <motion.span className="win-views-icon" layout={reduced ? false : "position"} layoutDependency={view} transition={motionTokens.snap}>
              <Icon name={viewIcons[tab]} size={16} />
            </motion.span>
            {here && (
              <motion.span className="win-views-label" initial={opened.current && { opacity: 0 }} animate={{ opacity: 1 }} transition={{ duration: 0.14, delay: reduced ? 0 : 0.06 }}>
                {label(tab)}
              </motion.span>
            )}
          </button>
        );
      })}
    </nav>
  );
}

interface DayProps {
  onCompleted: () => void;
  onReminders: () => void;
  /** Every open task: the next reminder may belong to another day. */
  tasks?: Task[];
  language: string;
  context?: { now: string; timezone: string };
  count: number;
  completed: number;
  online?: boolean;
  /** Showing the saved list while the background service starts. */
  syncing?: boolean;
}

/** The reminder that comes next, whatever day it is on. */
export function nextReminder(tasks: readonly Task[], now: number) {
  let next: Task | undefined;
  for (const task of tasks) {
    if (task.status !== "todo" || !task.reminderAt || Date.parse(task.reminderAt) <= now) continue;
    if (!next || Date.parse(task.reminderAt) < Date.parse(next.reminderAt!)) next = task;
  }
  return next;
}

/** How long until then, in the largest unit that says it. */
export function untilLabel(milliseconds: number, english: boolean) {
  const minutes = Math.ceil(milliseconds / 60_000);
  if (minutes < 60) return english ? `in ${minutes} min` : `${minutes} 分钟后提醒`;
  const hours = Math.round(minutes / 60);
  if (hours < 24) return english ? `in ${hours} h` : `${hours} 小时后提醒`;
  const days = Math.round(minutes / 1440);
  return english ? `in ${days} day${days === 1 ? "" : "s"}` : `${days} 天后提醒`;
}

/** How far along today is, and the next reminder. The same over all three lists, so changing the list
 *  does not move the page. */
export function WindowsDay({ onCompleted, onReminders, tasks = [], language, context, count, completed, online = true, syncing = false }: DayProps) {
  const english = language === "en";
  const [now, setNow] = useState(Date.now);
  useEffect(() => {
    const timer = setInterval(() => setNow(Date.now()), 20_000);
    return () => clearInterval(timer);
  }, []);
  if (!context) return <p className="win-day win-card"><Waiting english={english} online={online} /></p>;
  const updating = syncing && <small className="win-syncing">{english ? "Updating…" : "正在更新…"}</small>;
  const day = (options: Intl.DateTimeFormatOptions) =>
    new Intl.DateTimeFormat(language, { ...options, timeZone: context.timezone }).format(new Date(context.now));
  const date = english ? `${day({ weekday: "short" })}, ${day({ month: "short", day: "numeric" })}` : `${day({ month: "long", day: "numeric" })} ${day({ weekday: "short" })}`;
  const total = count + completed;
  const progress = english ? `${completed} done today, ${count} to go` : `今天已完成 ${completed} 件，还有 ${count} 件`;
  const clock = Math.max(now, Date.parse(context.now));
  const next = nextReminder(tasks, clock);
  const at = next?.reminderAt;
  const sameDay = !!at && dateOf(at, context.timezone) === dateOf(context.now, context.timezone);
  return (
    <div className="win-duo">
      <button type="button" className="win-card" aria-label={`${date}. ${progress}`} title={progress} onClick={onCompleted}>
        <Ring value={total ? completed / total : 0}><Icon name="check" size={18} /></Ring>
        <span>
          <b>{completed} / {total}</b>
          {updating || <time dateTime={context.now}>{date}</time>}
        </span>
      </button>
      <button type="button" className={`win-card ${at ? "" : "is-calm"}`} title={next?.title} onClick={onReminders}>
        <span className="win-tile"><Icon name="bell" size={20} /></span>
        <span>
          <b>{!at ? english ? "Reminders" : "提醒中心" : sameDay ? clockTime(at, context.timezone, language)
            : new Intl.DateTimeFormat(language, { month: "short", day: "numeric", timeZone: context.timezone }).format(new Date(at))}</b>
          <small>{at ? untilLabel(Date.parse(at) - clock, english) : english ? "None coming up" : "暂时没有提醒"}</small>
        </span>
      </button>
    </div>
  );
}

/** A ring that fills as the day gets done. */
function Ring({ value, children }: { value: number; children?: ReactNode }) {
  return (
    <span className="win-ring">
      <svg viewBox="0 0 48 48" aria-hidden="true">
        <defs><linearGradient id="win-ring" x1="0" y1="1" x2="1" y2="0"><stop stopColor="#4f8bff" /><stop offset="1" stopColor="#22c7b8" /></linearGradient></defs>
        <circle cx="24" cy="24" r="20.5" />
        <circle className="win-ring-fill" cx="24" cy="24" r="20.5" pathLength={1} style={{ strokeDashoffset: 1 - value, opacity: value ? 1 : 0 }} />
      </svg>
      {children}
    </span>
  );
}

/** Before the first list ever: says so when it is slow, and when it is not going to happen by itself. */
function Waiting({ english, online }: { english: boolean; online: boolean }) {
  const [slow, setSlow] = useState(false);
  useEffect(() => {
    const timer = setTimeout(() => setSlow(true), 5000);
    return () => clearTimeout(timer);
  }, []);
  if (!online) return english ? "Tasks not loaded yet" : "还没有读到任务";
  if (slow) return english ? "Starting the background service, this is taking longer than usual…" : "正在启动后台服务，比平时久一些…";
  return english ? "Waiting for tasks…" : "正在连接任务库…";
}

/** The finished one leaves upwards, the next one follows from below; the card they stand on stays. */
const NextSwap = forwardRef<HTMLDivElement, { children: ReactNode; reduced: boolean; first: boolean }>(function NextSwap({ children, reduced, first }, ref) {
  const present = useIsPresent();
  return (
    <motion.div ref={ref} className="win-next-item" inert={!present} aria-hidden={!present}
      initial={first ? false : { y: reduced ? 0 : 18, opacity: 0 }}
      animate={{ y: 0, opacity: 1, transition: { duration: reduced ? 0.12 : 0.32, delay: reduced ? 0 : 0.06, ease: [0.16, 0.8, 0.24, 1] } }}
      exit={{ y: reduced ? 0 : -10, opacity: 0, transition: { duration: reduced ? 0.12 : 0.1, ease: "easeOut" } }}>
      {children}
    </motion.div>
  );
});

/** What to do now: the one card in full colour. */
export function WindowsNext({ task, today, language, disabled, finishing, reduced, revealRef, onOpen, onMenu, onComplete, onPostpone }: {
  task?: Task;
  today?: string;
  language: string;
  disabled: boolean;
  finishing: boolean;
  reduced: boolean;
  revealRef: RefObject<HTMLElement | null>;
  onOpen: (task: Task) => void;
  onMenu: (task: Task, anchor: MenuAnchor) => void;
  onComplete: (task: Task) => void;
  onPostpone: (task: Task, anchor: MenuAnchor) => void;
}) {
  const english = language === "en";
  const shown = useRef(false);
  useEffect(() => { shown.current = !!task; });
  return (
    <section className="win-next" ref={revealRef} aria-label={english ? "Next" : "下一步"}>
      <AnimatePresence initial={false} mode="popLayout">
        {task && (
          <motion.div key="card" className="win-hero" initial={{ opacity: 0 }} animate={{ opacity: 1 }}
            exit={{ opacity: 0, transition: { duration: 0.09, ease: "easeOut" } }} transition={{ duration: 0.18 }}>
            <AnimatePresence initial={false} mode="popLayout">
              <NextSwap key={task.id} reduced={reduced} first={!shown.current}>
                <div className={finishing ? "is-finishing" : ""} {...menuTriggers((anchor) => onMenu(task, anchor))}>
                  <TaskMetadata task={task} language={language} today={today} compactToday />
                  <h1><button type="button" className="win-next-title" onClick={() => onOpen(task)}>{task.title}</button></h1>
                  <div className="win-actions">
                    <button type="button" className="win-go" disabled={disabled || finishing} onClick={() => onComplete(task)}>
                      <Tick />{english ? "Done" : "完成"}
                    </button>
                    <button type="button" className="win-quiet" disabled={disabled || finishing} aria-haspopup="menu" onClick={(event) => onPostpone(task, below(event))}>
                      <Icon name="clock" size={15} />{english ? "Later" : "推迟"}
                    </button>
                  </div>
                </div>
              </NextSwap>
            </AnimatePresence>
          </motion.div>
        )}
      </AnimatePresence>
    </section>
  );
}

export interface QuickOptions {
  tomorrow: boolean;
  priority: Priority;
}

export const defaultQuickOptions: QuickOptions = { tomorrow: false, priority: "none" };

export function quickPlan(today: string, options: QuickOptions) {
  return { scheduledDate: options.tomorrow ? shiftDate(today, 1) : today, priority: options.priority };
}

const priorityChoices = [
  ["none", "优先级", "Priority"], ["low", "低", "Low"],
  ["medium", "重要", "Important"], ["high", "紧急", "Urgent"],
] as const;

export function WindowsQuickOptions({ language, smart, options, onChange }: {
  language: string;
  smart: boolean;
  options: QuickOptions;
  onChange: (options: QuickOptions) => void;
}) {
  const english = language === "en";
  if (smart) return (
    <div className="win-quick-options" role="status">
      <Icon name="calendar" size={15} />
      {english ? "Enter to review the detected details" : "按回车预览识别结果，确认后再添加"}
    </div>
  );
  return (
    <div className="win-quick-options" role="group" aria-label={english ? "Quick task details" : "快速设置"}>
      <button type="button" aria-pressed={!options.tomorrow} onClick={() => onChange({ ...options, tomorrow: false })}>
        {english ? "Today" : "今天"}
      </button>
      <button type="button" aria-pressed={options.tomorrow} onClick={() => onChange({ ...options, tomorrow: true })}>
        {english ? "Tomorrow" : "明天"}
      </button>
      <label data-priority={options.priority}>
        <Icon name="flag" size={15} />
        <select aria-label={english ? "Priority" : "优先级"} value={options.priority}
          onChange={event => onChange({ ...options, priority: event.target.value as Priority })}>
          {priorityChoices.map(([value, zh, en]) => <option key={value} value={value}>{english ? en : zh}</option>)}
        </select>
      </label>
    </div>
  );
}

/** A page with nothing on it: a sign, what that means, and what to do about it. */
export function WindowsBlank({ icon, title, hint, heading: Heading = "h1", done = false, children }: {
  icon: IconName; title: string; hint?: string; heading?: "h1" | "h2"; done?: boolean; children?: ReactNode;
}) {
  return (
    <section className={`win-empty ${done ? "is-done" : ""}`}>
      <span className="win-empty-sign">{done ? <Tick /> : <Icon name={icon} size={30} />}</span>
      <Heading>{title}</Heading>
      {hint && <p>{hint}</p>}
      {children}
    </section>
  );
}

/** Nothing on the list. A finished day shows what it came to; an empty one says how to start. */
export function WindowsEmpty({ view, language, searching, completed, tomorrow = 0, onTomorrow }: {
  view: TaskView; language: string; searching: boolean; completed: number;
  /** What is planned for the day after, and the way there. */
  tomorrow?: number; onTomorrow?: () => void;
}) {
  const english = language === "en";
  const done = view === "today" && completed > 0 && !searching;
  const ahead = tomorrow > 0
    ? english ? `${tomorrow} waiting for tomorrow. Take a break.` : `明天有 ${tomorrow} 件在等，现在可以歇一会儿。`
    : english ? "Take a break." : "现在可以歇一会儿。";
  const copy = searching ? ["没有匹配的任务", "试试其他标题、项目或备注。", "No matches", "Try another title, project or note."]
    : view === "upcoming" ? ["接下来暂无安排", "给任务定个日期，就会按天排在这里。", "Nothing planned yet", "Give a task a date and it lines up here."]
    : done ? ["今天的事都做完了", `一共 ${completed} 件。${ahead}`, "All done for today", `${completed} in all. ${ahead}`]
    : ["从一件小事开始", "在下面写下要做的事，按 Enter 添加。", "Start with one small thing", "Write it below and press Enter."];
  return (
    <WindowsBlank icon={searching ? "search" : view === "upcoming" ? "calendar" : "plus"} done={done} title={copy[english ? 2 : 0]!} hint={copy[english ? 3 : 1]}>
      {done && tomorrow > 0 && onTomorrow && (
        <button type="button" className="pill secondary" onClick={onTomorrow}>{english ? "See tomorrow" : "看看明天"}</button>
      )}
    </WindowsBlank>
  );
}
