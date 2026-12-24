import { useId } from "react";
import { hintClass } from "./SettingsControls.js";
import { playSound, type DesktopSettings } from "./bridge.js";

export const SOUNDS = [
  ["system", "系统", "System"],
  ["chime", "风铃", "Chime"],
  ["drop", "水滴", "Drop"],
  ["wood", "木琴", "Marimba"],
  ["off", "静音", "Silent"],
] as const satisfies readonly (readonly [DesktopSettings["reminderSound"], string, string])[];

/** What a due reminder sounds like. Choosing one plays it. */
export function ReminderSound({ value, language, disabled, onChange }: {
  value: DesktopSettings["reminderSound"];
  language: string;
  disabled: boolean;
  onChange: (value: DesktopSettings["reminderSound"]) => void;
}) {
  const en = language === "en";
  const label = useId();
  return (
    <div className="tw:mt-6 tw:grid tw:gap-2">
      <span id={label} className="sound-label">{en ? "Reminder sound" : "提醒音"}</span>
      <div role="radiogroup" aria-labelledby={label} className="sound-choices">
        {SOUNDS.map(([name, zh, english]) => (
          <button type="button" key={name} role="radio" aria-checked={value === name} disabled={disabled}
            onClick={() => { void playSound(name).catch(() => {}); if (name !== value) onChange(name); }}>{en ? english : zh}</button>
        ))}
      </div>
      <p className={hintClass}>{en ? "Press one to hear it. Windows’ Do not disturb and full-screen apps keep it quiet." : "点一下可以试听。开着 Windows 勿扰或全屏时不会出声。"}</p>
    </div>
  );
}
