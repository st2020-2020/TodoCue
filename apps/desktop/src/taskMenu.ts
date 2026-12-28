import type { Task } from "@todocue/shared";
import { dayLabel, taskOverdue } from "./dates.js";
import type { MenuItem } from "./menuModel.js";
import { dueByToday, postponeChoices, type PostponeChoice } from "./postpone.js";

/** What a menu item does. The host (Panel) decides how: busy lock, refresh, confirmation. */
export interface TaskMenuCommands {
  complete(task: Task): void;
  snooze(task: Task): void;
  tomorrow(task: Task): void;
  /** Offers the other moments. Only where there is room for that menu. */
  postpone?(task: Task): void;
  edit(task: Task): void;
  cancel(task: Task): void;
  skip(task: Task): void;
  reopen(task: Task): void;
  /** Asks first: deleting is permanent. */
  requestDelete(task: Task): void;
}

/**
 * Commands that look the real implementation up when they run. A menu's items are built once, when
 * it opens, and a menu can stay open while the board refreshes; going through `current()` keeps
 * every command on the host's latest state (latest task version, latest busy flag) instead of the
 * render the menu happened to open in.
 */
export function delegateCommands(current: () => TaskMenuCommands): TaskMenuCommands {
  return {
    complete: (task) => current().complete(task),
    snooze: (task) => current().snooze(task),
    tomorrow: (task) => current().tomorrow(task),
    postpone: (task) => current().postpone?.(task),
    edit: (task) => current().edit(task),
    cancel: (task) => current().cancel(task),
    skip: (task) => current().skip(task),
    reopen: (task) => current().reopen(task),
    requestDelete: (task) => current().requestDelete(task),
  };
}

export interface TaskMenuContext {
  language: string;
  online: boolean;
  /** A write is already in flight; the items stay visible but disabled. */
  busy?: boolean;
  commands: TaskMenuCommands;
}

/**
 * Wording follows the native client's catalog (`Translations.swift`), except "cancel": a bare
 * "取消 / Cancel" read as "close this menu", so it says what it does to the task.
 */
const labels = {
  complete: ["完成", "Done"],
  snooze: ["稍后提醒 10 分钟", "Snooze for 10 minutes"],
  tomorrow: ["推迟到明天", "Put off until tomorrow"],
  postpone: ["推迟到…", "Put off until…"],
  edit: ["编辑…", "Edit…"],
  cancel: ["不做了", "Won't do"],
  skip: ["跳过本次", "Skip this occurrence"],
  reopen: ["重新打开", "Reopen"],
  delete: ["删除…", "Delete…"],
  saveAs: ["另存为…", "Save as…"],
} as const;
export type MenuLabel = keyof typeof labels;
/** One key per item, the same in both languages (the menu shows it on the right). */
const accessKeys: Partial<Record<MenuLabel, string>> = {
  complete: "D", snooze: "S", tomorrow: "T", postpone: "P", edit: "E", cancel: "W", skip: "K", reopen: "R", delete: "Delete",
};
export function menuLabel(key: MenuLabel, language: string) {
  return labels[key][language === "en" ? 1 : 0];
}

/**
 * The row menu, mirroring the native `TaskContextMenu`: an open task can be completed, snoozed,
 * put off, edited, dropped ("won't do") and, as a series instance, skipped; any other task
 * can be reopened or edited; every task can be deleted. Only deleting is styled as destructive:
 * dropping a task keeps it (it can be reopened). Each item has a one-key accelerator, shown on the
 * right, that picks it while the menu is open. All items are disabled while offline.
 */
export function taskMenuItems(task: Task, ctx: TaskMenuContext): MenuItem[] {
  const disabled = !ctx.online || !!ctx.busy;
  const at = (key: MenuLabel) => menuLabel(key, ctx.language);
  const { commands } = ctx;
  const item = (
    id: string,
    key: MenuLabel,
    icon: Extract<MenuItem, { kind: "item" }>["icon"],
    run: (task: Task) => void,
    danger = false,
  ): MenuItem => {
    const accessKey = accessKeys[key];
    return {
      kind: "item", id, label: at(key), icon, danger, disabled, onSelect: () => run(task),
      ...(accessKey ? { accessKey, shortcut: accessKey === "Delete" ? "Del" : accessKey } : {}),
    };
  };
  const separator: MenuItem = { kind: "separator" };
  const remove = item("delete", "delete", "trash", commands.requestDelete, true);
  if (task.status === "todo") {
    return [
      item("complete", "complete", "check", commands.complete),
      item("snooze", "snooze", "snooze", commands.snooze),
      item("tomorrow", "tomorrow", "tomorrow", commands.tomorrow),
      ...(commands.postpone ? [item("postpone", "postpone", "calendar", commands.postpone)] : []),
      item("edit", "edit", "edit", commands.edit),
      separator,
      item("cancel", "cancel", "close", commands.cancel),
      ...(task.seriesId ? [item("skip", "skip", "skip", commands.skip)] : []),
      separator,
      remove,
    ];
  }
  return [
    item("reopen", "reopen", "repeat", commands.reopen),
    item("edit", "edit", "edit", commands.edit),
    separator,
    remove,
  ];
}

/** Missed today, a deadline is missed by the hour. */
function missNote(due: string, { language, today }: { language: string; today: string }): string {
  if (due === today) return language === "en" ? "Past the deadline" : "晚于截止时间";
  return language === "en" ? `Past the deadline, ${dayLabel(due, language, today)}` : `晚于截止日 ${dayLabel(due, language, today)}`;
}

/**
 * Putting a task off: a moment each, with the exact time beside it, and one press is all. The last
 * two are for any other day, and for no day at all; an instance of a repeating task is skipped
 * instead, because the next one is coming anyway.
 */
export function postponeMenuItems(task: Task, ctx: {
  language: string;
  today: string;
  now?: number;
  disabled: boolean;
  onPick: (choice: PostponeChoice) => void;
  onCustom: () => void;
  onUnplan: () => void;
  onSkip: () => void;
}): MenuItem[] {
  const en = ctx.language === "en";
  const { disabled } = ctx;
  const now = ctx.now ?? Date.now();
  const planned = !!(task.scheduledDate || task.scheduledAt);
  return [
    { kind: "title", label: en ? "Put off until" : "推迟到" },
    ...postponeChoices(task, ctx.today, ctx.language, now).map((choice): MenuItem => ({
      kind: "item", id: choice.key, label: choice.label, icon: choice.icon, detail: choice.at, disabled,
      ...(choice.misses ? { note: missNote(choice.misses, ctx) } : {}),
      onSelect: () => ctx.onPick(choice),
    })),
    { kind: "separator" },
    { kind: "item", id: "custom", label: en ? "Pick a day and time…" : "选日期和时间…", icon: "calendar", disabled, onSelect: ctx.onCustom },
    ...(task.seriesId ? [{ kind: "item", id: "skip", label: menuLabel("skip", ctx.language), icon: "skip", disabled, onSelect: ctx.onSkip } satisfies MenuItem]
      : planned && !dueByToday(task, ctx.today, now) ? [{ kind: "item", id: "unplan", label: en ? "No day for now" : "先不定日期", icon: "tray", disabled, onSelect: ctx.onUnplan } satisfies MenuItem] : []),
  ];
}

/** The attachment menu (native: `.contextMenu { Button("另存为…") }`). */
export function attachmentMenuItems(ctx: { language: string; available: boolean; save: () => void }): MenuItem[] {
  return [{
    kind: "item",
    id: "save",
    label: menuLabel("saveAs", ctx.language),
    icon: "download",
    disabled: !ctx.available,
    onSelect: ctx.save,
  }];
}

/** The permanent-delete confirmation, shared by every place that can ask for it. */
export function deleteConfirmText(language: string) {
  const en = language === "en";
  return {
    title: en ? "Delete this task?" : "删除这个任务？",
    body: en
      ? "Move this task to Trash. You can restore it and its attachments from Data protection within 7 days."
      : "任务将移入回收站，7 天内可在「数据保护」中恢复任务及附件。",
    confirm: en ? "Delete task" : "删除任务",
    cancel: en ? "Cancel" : "取消",
  };
}
