import { useId, useLayoutEffect, useRef } from "react";
import type { Task } from "@todocue/shared";
import { Icon, type IconName } from "./icons.js";
import "./snooze.css";

export type Rethink = "split" | "time" | "unplan" | "drop";

/**
 * Something that has been put off again and again rarely needs one more day. Four other ways to deal
 * with it, each one press; the panel does the rest.
 */
export function RethinkDialog({ task, language, disabled, onChoose, onCancel }: {
  task: Task;
  language: string;
  disabled: boolean;
  onChoose: (way: Rethink) => void;
  onCancel: () => void;
}) {
  const en = language === "en";
  const dialog = useRef<HTMLDialogElement>(null);
  const heading = useId();
  useLayoutEffect(() => {
    const modal = dialog.current!;
    modal.showModal();
    return () => modal.close();
  }, []);
  const planned = !!(task.scheduledDate || task.scheduledAt);
  const ways: { key: Rethink; icon: IconName; title: string; hint: string }[] = [
    { key: "split", icon: "list", title: en ? "Break it into steps" : "拆成几小步", hint: en ? "Do just the first one today" : "今天只做第一步" },
    { key: "time", icon: "bell", title: en ? "Give it a time" : "定一个时间", hint: en ? "And be reminded then" : "到点提醒你" },
    ...(planned && !task.seriesId ? [{ key: "unplan" as const, icon: "tray" as const, title: en ? "No date for now" : "先不定日期", hint: en ? "Out of the way, still in All" : "不再每天出现，仍在「全部」里" }] : []),
    { key: "drop", icon: "close", title: en ? "Let it go" : "不做了", hint: en ? "You can bring it back" : "随时可以找回来" },
  ];
  return (
    <dialog ref={dialog} className="snooze-dialog rethink-dialog" aria-labelledby={heading}
      onKeyDown={(event) => event.stopPropagation()} onCancel={(event) => { event.preventDefault(); onCancel(); }}
      onClick={(event) => { if (event.target === dialog.current) onCancel(); }}>
      <form method="dialog" onSubmit={(event) => event.preventDefault()}>
        <h2 id={heading}>{en ? `Put off ${task.deferrals ?? 0} times` : `已经推迟 ${task.deferrals ?? 0} 次了`}</h2>
        <p className="snooze-title" title={task.title}>{task.title}</p>
        <div className="rethink-ways">
          {ways.map((way) => (
            <button type="button" key={way.key} disabled={disabled} onClick={() => onChoose(way.key)}>
              <Icon name={way.icon} size={17} /><span>{way.title}<small>{way.hint}</small></span>
            </button>
          ))}
        </div>
        <div className="snooze-actions"><button type="button" onClick={onCancel}>{en ? "Leave it" : "先不改"}</button></div>
      </form>
    </dialog>
  );
}
