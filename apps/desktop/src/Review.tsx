import { useEffect, useRef, useState } from "react";
import { motion } from "motion/react";
import type { PlannerSnapshot, Task, WeekReview } from "@todocue/shared";
import { client, copyText } from "./bridge.js";
import { describeError } from "./errors.js";
import { Icon } from "./icons.js";
import { RollingNumber } from "./RollingNumber.js";
import { useReducedMotion } from "./useReducedMotion.js";
import { byDay, comparison, heights, neighbour, span, weekdayName, weeklyReport, weekLabel } from "./weekReview.js";
import type { WorkspaceProps } from "./workspace.js";
import "./review.css";

/**
 * One week on a page: how much got done, on which days, for what, and what kept being put off.
 * Finished work and focused time are two measures, so they are two charts over the same days. A day
 * can be picked, by pointer or keyboard, and the list below then shows that day.
 */
export function Review({ board, language, openTask, onRethink }: WorkspaceProps & { onRethink: (task: Task) => void }) {
  const en = language === "en";
  const reduced = useReducedMotion();
  const [week, setWeek] = useState<string>();
  const [review, setReview] = useState<WeekReview>();
  const [hidden, setHidden] = useState(false);
  const [failed, setFailed] = useState("");
  const [day, setDay] = useState<string | null>(null);
  const [message, setMessage] = useState("");
  const [reload, setReload] = useState(0);
  const latest = useRef(0);

  useEffect(() => {
    const id = ++latest.current;
    Promise.all([client.review(week), client.request<PlannerSnapshot>("GET", "/planner")]).then(([next, planner]) => {
      if (id !== latest.current) return;
      setReview(next);
      setHidden(planner.privacy);
      setFailed("");
    }).catch((error) => { if (id === latest.current) setFailed(describeError(error, language)); });
    return () => { latest.current++; };
  }, [board, week, reload, language]);

  if (failed) return <div className="review" role="alert">{failed}
    <button type="button" className="planner-action" onClick={() => setReload((value) => value + 1)}>{en ? "Retry" : "重试"}</button></div>;
  if (!review) return <p className="review" role="status">{en ? "Adding up the week…" : "正在整理这一周…"}</p>;
  if (hidden) return <p className="review review-quiet">{en ? "Privacy mode hides the review." : "隐私模式下不显示回顾。"}</p>;

  const current = review.today >= review.from && review.today <= review.to;
  const go = (weeks: number) => { setWeek(neighbour(review, weeks)); setDay(null); setMessage(""); };
  const pieces = (value: number) => (en ? `${value} ${value === 1 ? "task" : "tasks"}` : `${value} 件`);
  const picked = review.days.find((entry) => entry.date === day);
  const done = byDay(review, day);
  const most = Math.max(...review.projects.map((project) => project.completed), 1);
  const charts = [
    { key: "done", name: en ? "Finished" : "完成", values: review.days.map((entry) => entry.completed), say: String },
    { key: "focus", name: en ? "Focused" : "专注", values: review.days.map((entry) => entry.focusMinutes), say: (value: number) => (value >= 60 ? `${Math.round(value / 6) / 10}h` : `${value}m`) },
  ];
  const tall: Record<string, number[]> = Object.fromEntries(charts.map((chart) => [chart.key, heights(chart.values)]));
  const open = async (id: string) => {
    try {
      openTask((await client.getTask(id)).task);
    } catch (error) {
      setMessage(describeError(error, language));
    }
  };
  async function rethink(id: string) {
    try {
      onRethink((await client.getTask(id)).task);
    } catch (error) {
      setMessage(describeError(error, language));
    }
  }
  async function copy() {
    try {
      const { privacy } = await client.request<PlannerSnapshot>("GET", "/planner");
      if (privacy) return setHidden(true);
      setMessage((await copyText(weeklyReport(review!, language))) ? (en ? "Weekly report copied." : "周报已复制。") : (en ? "Clipboard unavailable." : "无法访问剪贴板。"));
    } catch (error) {
      setMessage(describeError(error, language));
    }
  }

  return (
    <div className="review">
      <div className="review-week">
        <button type="button" className="icon-button" aria-label={en ? "Previous week" : "上一周"} onClick={() => go(-1)}><Icon name="back" size={16} /></button>
        <strong>{weekLabel(review.from, review.to, language)}</strong>
        <button type="button" className="icon-button is-next" aria-label={en ? "Next week" : "下一周"} disabled={review.to >= review.today} onClick={() => go(1)}><Icon name="back" size={16} /></button>
        {!current && <button type="button" className="review-now" onClick={() => { setWeek(undefined); setDay(null); }}>{en ? "This week" : "回到这周"}</button>}
      </div>

      <section className="review-sum">
        <div>
          <p><RollingNumber className="review-number" value={review.completed} /><span>{en ? (review.completed === 1 ? "task done" : "tasks done") : "件完成"}</span></p>
          <small>{comparison(review.completed, review.previous.completed, language, pieces) ?? (en ? "Nothing finished yet" : "还没有完成的事")}</small>
        </div>
        <div>
          <p>{review.focusMinutes >= 60 && <><RollingNumber className="review-number" value={Math.floor(review.focusMinutes / 60)} /><span>{en ? "h" : "小时"}</span></>}
            <RollingNumber className="review-number is-minutes" value={review.focusMinutes % 60} /><span>{en ? "min focused" : "分专注"}</span></p>
          <small>{comparison(review.focusMinutes, review.previous.focusMinutes, language, (value) => span(value, language)) ?? (en ? "No focus sessions yet" : "还没有专注记录")}</small>
        </div>
      </section>

      <section className="review-days" aria-label={en ? "Day by day" : "每天的情况"}>
        <div className="review-legend" aria-hidden="true">
          {charts.map((chart) => <span key={chart.key} className={`is-${chart.key}`}>{chart.name}</span>)}
        </div>
        <div className="review-columns">
          {review.days.map((entry, index) => {
            const says = `${weekdayName(entry.date, language, true)}${en ? ", " : "，"}${en ? "finished" : "完成"} ${pieces(entry.completed)}${en ? ", focused " : "，专注 "}${span(entry.focusMinutes, language)}`;
            return (
              <button type="button" key={entry.date} className={`review-day ${entry.date === review.today ? "is-today" : ""} ${entry.date > review.today ? "is-ahead" : ""}`}
                aria-pressed={day === entry.date} aria-label={says} title={says} onClick={() => setDay(day === entry.date ? null : entry.date)}>
                {charts.map((chart) => {
                  const value = chart.values[index]!;
                  return (
                    <span key={chart.key} className={`review-plot is-${chart.key}`} aria-hidden="true">
                      <span className="review-area">
                        <motion.i initial={reduced ? false : { scaleY: 0 }} animate={{ scaleY: 1 }}
                          key={`${review.from}:${value}`} style={{ height: `${tall[chart.key]![index]! * 100}%` }}
                          transition={reduced ? { duration: 0 } : { type: "spring", stiffness: 260, damping: 26, delay: 0.035 * index }} />
                        {value > 0 && <span className="review-value" style={{ bottom: `${tall[chart.key]![index]! * 100}%` }}>{chart.say(value)}</span>}
                      </span>
                    </span>
                  );
                })}
                <span className="review-weekday" aria-hidden="true">{weekdayName(entry.date, language)}</span>
              </button>
            );
          })}
        </div>
      </section>

      {review.projects.length > 0 && <section>
        <h3>{en ? "Where it went" : "做了什么"}</h3>
        <ul className="review-projects">
          {review.projects.map((project) => (
            <li key={project.project ?? ""}>
              <span className="review-project">{project.project ?? (en ? "No project" : "没有归类")}</span>
              <span className="review-count">{pieces(project.completed)}{project.focusMinutes > 0 && <small> · {span(project.focusMinutes, language)}</small>}</span>
              <span className="review-track"><motion.i initial={reduced ? false : { scaleX: 0 }} animate={{ scaleX: 1 }} style={{ width: `${(project.completed / most) * 100}%` }}
                transition={reduced ? { duration: 0 } : { type: "spring", stiffness: 220, damping: 28 }} /></span>
            </li>
          ))}
        </ul>
      </section>}

      {review.deferred.length > 0 && <section>
        <h3>{en ? "Put off this week" : "这周推迟过"}</h3>
        <ul className="review-tasks">
          {review.deferred.map((task) => (
            <li key={task.id}>
              <button type="button" className="review-title" onClick={() => void open(task.id)}>{task.title}
                <small>{task.status !== "todo" ? (en ? `${task.total}× in all, done now` : `一共 ${task.total} 次，已经处理了`) : en ? `${task.count}× this week, ${task.total}× in all` : `这周 ${task.count} 次，一共 ${task.total} 次`}</small></button>
              {task.status === "todo" && <button type="button" className="planner-action" onClick={() => void rethink(task.id)}>{en ? "Rethink" : "换个办法"}</button>}
            </li>
          ))}
        </ul>
      </section>}

      <section>
        <h3>{picked ? `${weekdayName(picked.date, language, true)}` : en ? "Finished this week" : "这周完成的"}
          {picked && <button type="button" className="review-now" onClick={() => setDay(null)}>{en ? "Whole week" : "看整周"}</button>}</h3>
        {done.length ? done.map(({ date, tasks }) => (
          <div key={date} className="review-done">
            {!picked && <h4>{weekdayName(date, language, true)}</h4>}
            <ul>{tasks.map((task) => <li key={task.id}><Icon name="check" size={13} />
              <button type="button" className="review-title" onClick={() => void open(task.id)}>{task.title}</button></li>)}</ul>
          </div>
        )) : <p className="review-quiet">{picked ? (en ? "Nothing finished that day." : "这一天没有完成的事。") : en ? "Finish something and it shows up here." : "完成一件事，就会出现在这里。"}</p>}
      </section>

      <div className="review-foot">
        <button type="button" className="planner-action" disabled={!review.completed && !review.deferred.length} onClick={() => void copy()}>{en ? "Copy as weekly report" : "复制成周报"}</button>
        <span role="status">{message}</span>
      </div>
    </div>
  );
}
