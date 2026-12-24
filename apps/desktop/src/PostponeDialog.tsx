import { useId, useLayoutEffect, useRef, useState } from "react";
import { DateTime } from "luxon";
import type { Task } from "@todocue/shared";
import { DatePicker } from "./DatePicker.js";
import { dayLabel, shiftDate } from "./dates.js";
import { deadlineMoves, missedDeadline, wallTime, type PostponeTarget } from "./postpone.js";
import "./snooze.css";

/** Any other day, and a time if it needs one. Opens on tomorrow, with the time the task has. */
export function PostponeDialog({ task, today, language, disabled, onCancel, onConfirm }: {
  task: Task;
  today: string;
  language: string;
  disabled: boolean;
  onCancel: () => void;
  onConfirm: (target: PostponeTarget) => void;
}) {
  const en = language === "en";
  const dialog = useRef<HTMLDialogElement>(null);
  const heading = useId();
  const own = task.scheduledAt ? DateTime.fromISO(task.scheduledAt, { zone: task.timezone }).toFormat("HH:mm") : "";
  const [date, setDate] = useState(shiftDate(today, 1));
  const [time, setTime] = useState(own);
  const [remind, setRemind] = useState(!!task.reminderAt || !own);
  useLayoutEffect(() => {
    const modal = dialog.current!;
    modal.showModal();
    return () => modal.close();
  }, []);
  const at = time ? DateTime.fromISO(`${date}T${time}`, { zone: task.timezone }) : null;
  const past = date < today || !!at && +at <= Date.now();
  // An untouched time keeps the task's own reminder, however long before the task that is.
  const target: PostponeTarget = time === own && !!own && remind === !!task.reminderAt ? { date } : { date, time: time || null, remind: !!time && remind };
  const moves = !past && date > today && deadlineMoves(task, target, today);
  const misses = past ? null : missedDeadline(task, { date, time: time || null }, today);
  return (
    <dialog ref={dialog} className="snooze-dialog postpone-dialog" aria-labelledby={heading}
      onKeyDown={(event) => event.stopPropagation()} onCancel={(event) => { event.preventDefault(); onCancel(); }}>
      <form onSubmit={(event) => { event.preventDefault(); event.stopPropagation(); if (!disabled && !past) onConfirm(target); }}>
        <h2 id={heading}>{en ? "Put off until" : "推迟到"}</h2>
        <p className="snooze-title" title={task.title}>{task.title}</p>
        <DatePicker value={date} language={language} min={today} onChange={setDate} />
        <div className="postpone-time">
          <label>{en ? "Time" : "时间"}
            <input type="time" value={time} aria-label={en ? "Time, optional" : "时间，可以不填"} onChange={(event) => setTime(event.target.value)} />
          </label>
          {time
            ? <label><input type="checkbox" checked={remind} onChange={(event) => setRemind(event.target.checked)} />{en ? "Remind me" : "到点提醒我"}</label>
            : <span>{en ? "Any time that day" : "不填就是当天任何时间"}</span>}
        </div>
        {moves && <p className="postpone-moves">{en ? "Its deadline moves to that day too." : "截止日也会改到这一天。"}</p>}
        {(past || misses) && <p className="postpone-note" role="status">{past
          ? en ? "That time has passed. Pick a later one." : "这个时间已经过了，选晚一点的。"
          : en ? `The deadline is ${dayLabel(misses!, language, today)}.` : `会晚于截止日（${dayLabel(misses!, language, today)}）。`}</p>}
        <div className="snooze-actions">
          <button type="button" onClick={onCancel}>{en ? "Cancel" : "取消"}</button>
          <button type="submit" disabled={disabled || past}>{`${dayLabel(date, language, today)}${time ? ` ${wallTime(time, language)}` : ""}`}</button>
        </div>
      </form>
    </dialog>
  );
}
