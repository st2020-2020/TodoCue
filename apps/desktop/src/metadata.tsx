import type { CSSProperties } from "react";
import type { Task } from "@todocue/shared";
import { clockTime, dayLabel, dateOf, instantLabel, taskOverdue } from "./dates.js";
import { Icon } from "./icons.js";
import { phrases, translate } from "./i18n.js";
import { originLabel } from "./activityLog.js";
import { platform } from "./platform.js";
import { isStuck } from "./postpone.js";

export function timeLabel(
  instant: string,
  timezone: string,
  language: string,
  today?: string,
) {
  return instantLabel(instant, timezone, language, today);
}
export function estimateLabel(minutes: number, language: string) {
  if (minutes < 60) return phrases(language).estimateMinutes(minutes);
  const hours = Math.floor(minutes / 60),
    rest = minutes % 60;
  return phrases(language).estimateHours(hours, rest);
}
export function priorityLabel(priority: Task["priority"], language: string) {
  if (priority === "none") return undefined;
  return translate(language)(({ low: "priorityLow", medium: "priorityMedium", high: "priorityHigh" } as const)[priority]);
}
/** A stable hue per project name, so a project's dot has the same colour wherever it appears. */
export function projectHue(project: string) {
  let hash = 0;
  for (const char of project) hash = (hash * 31 + char.codePointAt(0)!) >>> 0;
  return hash % 360;
}
function OriginBadge({ origin, language }: { origin: string; language: string }) {
  const agent = origin.startsWith("mcp");
  return (
    <span className={`origin-badge ${agent ? "is-agent" : ""}`}
      title={(language === "en" ? "Added by " : "由 ") + originLabel(origin, language) + (language === "en" ? "" : " 添加")}>
      <Icon name={agent ? "sparkle" : "keyboard"} size={platform === "windows" ? 13 : 10} />
      {agent ? "AI" : "CLI"}
    </span>
  );
}
export function TaskMetadata({
  task,
  language,
  today,
  showProject = true,
  omitTodayTime = false,
  compactToday = false,
  markPriority = true,
  day,
}: {
  /** The day whose heading the task stands under. */
  day?: string;
  task: Task;
  language: string;
  today?: string;
  showProject?: boolean;
  omitTodayTime?: boolean;
  compactToday?: boolean;
  /** Every priority gets a flag at the start of the line, its fill and colour saying how urgent:
   *  low outlined, important solid ink, urgent solid red. The tick circle is the same on every row. */
  markPriority?: boolean;
}) {
  const zh = language !== "en";
  const scheduled = task.scheduledAt
    ? timeLabel(task.scheduledAt, task.timezone, language, today)
    : task.scheduledDate
      ? dayLabel(task.scheduledDate, language, today)
      : null;
  const due = task.dueAt
    ? timeLabel(task.dueAt, task.timezone, language, today)
    : task.dueDate
      ? dayLabel(task.dueDate, language, today)
      : null;
  const omit = task.scheduledAt
    ? omitTodayTime && dateOf(task.scheduledAt, task.timezone) === (day ?? today)
    : day ? task.scheduledDate === day : compactToday && !!today && task.scheduledDate === today;
  const overdue = taskOverdue(task, today ?? dateOf(new Date().toISOString(), task.timezone));
  // In today's list a date-only deadline of today is already the "Due today" heading.
  const omitDue = compactToday && !!today && task.dueDate === today && !overdue;
  // Windows says how late something is, once; the day it was planned for adds nothing to that.
  const plain = platform === "windows";
  const dueDay = task.dueDate ?? (task.dueAt ? dateOf(task.dueAt, task.timezone) : null);
  const days = plain && overdue && today && dueDay ? Math.round((Date.parse(today) - Date.parse(dueDay)) / 864e5) : 0;
  const late = days > 0 ? (zh ? `逾期 ${days} 天` : `${days} day${days === 1 ? "" : "s"} late`) : null;
  if (plain) {
    // Every detail is a sign and a word, so whatever comes first stands on the same line in every row.
    const words = { low: zh ? "低优先级" : "Low priority", medium: zh ? "重要" : "Important", high: zh ? "紧急" : "Urgent" };
    const reminder = task.reminderAt && task.reminderAt !== task.scheduledAt
      ? dateOf(task.reminderAt, task.timezone) === today ? clockTime(task.reminderAt, task.timezone, language) : timeLabel(task.reminderAt, task.timezone, language, today)
      : null;
    return (
      <span className="task-meta">
        {late && <span className="overdue"><Icon name="alarm" size={13} />{late}</span>}
        {markPriority && task.priority !== "none" && (
          <span className={`priority-word is-${task.priority}`} aria-hidden="true"><Icon name="flag" size={13} />{words[task.priority]}</span>
        )}
        {scheduled && !omit && !late && <span><Icon name="calendar" size={13} />{scheduled}</span>}
        {due && !omitDue && !late && <span className={overdue ? "overdue" : ""}><Icon name="alarm" size={13} />{zh ? "截止 " : "Due "}{due}</span>}
        {showProject && task.project && <span className="project-badge"><Icon name="folder" size={13} />{task.project}</span>}
        {task.estimateMinutes ? <span><Icon name="clock" size={13} />{estimateLabel(task.estimateMinutes, language)}</span> : null}
        {reminder && <span><Icon name="bell" size={13} />{reminder}</span>}
        {task.attachments.length > 0 && <span><Icon name="paperclip" size={13} />{task.attachments.length}</span>}
        {isStuck(task) && <span><Icon name="tomorrow" size={13} />{zh ? `推迟 ${task.deferrals} 次` : `Put off ${task.deferrals}×`}</span>}
        {task.origin && <OriginBadge origin={task.origin} language={language} />}
        {task.seriesId && <span><Icon name="repeat" size={13} />{zh ? "重复" : "Repeats"}</span>}
      </span>
    );
  }
  return (
    <span className="task-meta">
      {markPriority && task.priority !== "none" && (
        <span className="priority-flag" data-level={task.priority}><Icon name="flag" size={11} /></span>
      )}
      {scheduled && !omit && <span>{scheduled}</span>}
      {due && !omitDue && (
        <span className={overdue ? "overdue" : ""}>
          {compactToday && <Icon name="clock" size={12} />}
          {zh ? "截止 " : "Due "}{due}
        </span>
      )}
      {showProject && task.project && (
        <span className="project-badge" style={{ "--project-hue": projectHue(task.project) } as CSSProperties}>{task.project}</span>
      )}
      {task.estimateMinutes ? (
        <span>{estimateLabel(task.estimateMinutes, language)}</span>
      ) : null}
      {task.attachments.length > 0 && (
        <span>
          <Icon name="paperclip" size={10} />
          {task.attachments.length}
        </span>
      )}
      {task.reminderAt && <Icon name="bell" size={10} />}
      {task.origin && <OriginBadge origin={task.origin} language={language} />}
      {task.seriesId && <Icon name="repeat" size={10} />}
    </span>
  );
}
