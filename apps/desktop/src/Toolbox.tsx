import { Component, lazy, Suspense, useEffect, useId, useRef, useState, type ReactNode } from "react";
import { Icon, type IconName } from "./icons.js";
import { platform } from "./platform.js";
import { translate } from "./i18n.js";
import type { Task } from "@todocue/shared";
import type { WorkspaceProps } from "./workspace.js";
import "./toolbox.css";

const SmartCapture = lazy(() => import("./SmartCapture.js").then(module => ({ default: module.SmartCapture })));
const Inbox = lazy(() => import("./Inbox.js").then(module => ({ default: module.Inbox })));
const Focus = lazy(() => import("./Focus.js").then(module => ({ default: module.Focus })));
const Review = lazy(() => import("./Review.js").then(module => ({ default: module.Review })));
const Planner = lazy(() => import("./Planner.js").then(module => ({ default: module.Planner })));
const Checklists = lazy(() => import("./Checklists.js").then(module => ({ default: module.Checklists })));
const Workflow = lazy(() => import("./Workflow.js").then(module => ({ default: module.Workflow })));
const ReminderPolicy = lazy(() => import("./ReminderPolicy.js").then(module => ({ default: module.ReminderPolicy })));
const Protection = lazy(() => import("./Protection.js").then(module => ({ default: module.Protection })));
const Outlook = lazy(() => import("./Outlook.js").then(module => ({ default: module.Outlook })));
const Activity = lazy(() => import("./Activity.js").then(module => ({ default: module.Activity })));
const Sync = lazy(() => import("./Sync.js").then(module => ({ default: module.Sync })));
const Updates = lazy(() => import("./Updates.js").then(module => ({ default: module.Updates })));

const tools = {
  tools: ["tools", "工作台", "Workspace"],
  capture: ["plus", "智能录入", "Smart capture", "粘贴多行 快速添加 paste add"],
  reminders: ["bell", "提醒中心", "Reminders", "错过 延后 snooze overdue"],
  inbox: ["folder", "暂存箱", "Inbox", "未安排 unplanned"],
  focus: ["clock", "专注计时", "Focus timer", "番茄钟 工时 estimate"],
  planner: ["tomorrow", "今天的规划与日报", "Plan & review", "推荐 工作量 总结 report workload"],
  review: ["timeline", "每周回顾", "Weekly review", "周报 统计 推迟 专注 week report statistics"],
  batch: ["priority", "批量处理", "Batch actions", "改期 完成 项目 优先级 reschedule"],
  checklists: ["check", "模板与子任务", "Templates & subtasks", "清单 checklist"],
  workflow: ["paperclip", "工作流与上下文", "Workflow & context", "链接 等待 Git PR AI"],
  outlook: ["calendar", "Outlook 日历交换", "Outlook calendar", "ICS 导入 导出 import export"],
  policy: ["snooze", "勿扰与隐私", "Quiet hours & privacy", "提醒策略 静音 notifications mute"],
  protection: ["trash", "回收站与备份", "Trash & backups", "恢复 还原 restore"],
  activity: ["sparkle", "AI 与命令行改动", "AI & command-line changes", "撤销 MCP Claude agent 助手 undo"],
  sync: ["laptop", "多台电脑同步", "Sync computers", "OneDrive 坚果云 WebDAV 网盘 云 cloud nutstore"],
  updates: ["download", "检查更新", "Check for updates", "版本 release"],
} satisfies Record<string, [IconName, string, string, string?]>;

export type ToolId = keyof typeof tools;

/** Pages that are sides of one thing share a door, and switch among themselves at the top. */
const families: { icon: IconName; name: [string, string]; hint: [string, string]; pages: [ToolId, string, string][] }[] = [
  { icon: "tray", name: ["收件箱", "Inbox"], hint: ["没排期的、错过的提醒、成批处理", "Unplanned, missed reminders, many at once"], pages: [["inbox", "暂存", "Ideas"], ["reminders", "提醒", "Reminders"], ["batch", "批量", "Batch"]] },
  { icon: "timeline", name: ["计划与回顾", "Plan & review"], hint: ["今天做得完吗，这周做了什么", "What fits today, what the week held"], pages: [["planner", "今天", "Today"], ["review", "这一周", "This week"]] },
  { icon: "check", name: ["步骤与资料", "Steps & links"], hint: ["拆成几步、模板、链接和等待", "Steps, templates, links and waiting"], pages: [["checklists", "步骤与模板", "Steps"], ["workflow", "链接与等待", "Links"]] },
];
/** These live in the settings; here they only turn up when searched for. */
const inSettings: ToolId[] = ["outlook", "policy", "protection", "sync", "updates"];
export function isTool(route: string): route is ToolId {
  return Object.hasOwn(tools, route);
}
export function toolLabel(tool: ToolId, language: string) {
  return tools[tool][language === "en" ? 2 : 1];
}

export class PageBoundary extends Component<{ children: ReactNode; language: string }, { failed: boolean }> {
  state = { failed: false };
  static getDerivedStateFromError() { return { failed: true }; }
  render() {
    if (!this.state.failed) return this.props.children;
    return <p role="alert" className="tool-status">{translate(this.props.language)("pageUnavailable")}</p>;
  }
}

type ToolboxProps = WorkspaceProps & {
  tool: ToolId;
  onTool: (tool: ToolId) => void;
  /** Another way with a task that keeps being put off. */
  onRethink: (task: Task) => void;
  initialText: string;
  onDone: () => void;
};

function Directory({ board, language, openTask, task, onTool }: ToolboxProps) {
  const english = language === "en";
  const [query, setQuery] = useState("");
  const [active, setActive] = useState(0);
  const results = useRef<HTMLDivElement>(null);
  const listId = useId();
  const term = query.trim().toLocaleLowerCase();
  type Option = { key: string; label: string; hint?: string; icon: IconName; run: () => void };
  const page = (name: ToolId, hint?: string): Option => ({ key: name, label: toolLabel(name, language), hint, icon: tools[name][0], run: () => onTool(name) });
  const side = english ? 1 : 0;
  const door = (index: number): Option => {
    const { icon, name, hint, pages } = families[index]!;
    return { key: pages[0]![0], label: name[side], hint: hint[side], icon, run: () => onTool(pages[0]![0]) };
  };
  const options: Option[] = term
    ? (Object.keys(tools) as ToolId[])
      .filter(name => name !== "tools" && (name !== "updates" || platform === "windows"))
      .filter(name => tools[name].join(" ").toLocaleLowerCase().includes(term)).map(name => page(name, inSettings.includes(name) ? (english ? "In Settings" : "在设置里") : undefined))
    : [
      page("capture", english ? "Paste several lines, check, add" : "粘贴几行，核对后一起加"),
      door(0),
      page("focus", english ? "A timer that also shows on the edge bar" : "计时会显示在桌面浮条上"),
      door(1), door(2),
      page("activity", english ? "See and undo what AI added" : "看看 AI 加了什么，可以撤销"),
    ];
  if (term) {
    let count = 0;
    for (const item of board.all) {
      if (!item.title.toLocaleLowerCase().includes(term)) continue;
      options.push({ key: item.id, label: item.title, icon: "open", run: () => openTask(item) });
      if (++count === 25) break;
    }
  }
  const current = Math.max(0, Math.min(active, options.length - 1));
  useEffect(() => {
    results.current?.children[current]?.scrollIntoView({ block: "nearest" });
  }, [current, term]);
  const placeholder = english ? "Find a command or task" : "搜索操作或任务";
  return <section className="tool-directory tile frost">
    <label className="tool-query">
      <Icon name="search" size={16} />
      <input autoFocus type="search" role="combobox" aria-expanded aria-controls={listId} aria-label={placeholder}
        aria-activedescendant={options.length ? `${listId}-${current}` : undefined} placeholder={placeholder}
        value={query} onChange={event => { setQuery(event.target.value); setActive(0); }}
        onKeyDown={event => {
          if (event.nativeEvent.isComposing) return;
          if (event.key === "Escape" && query) {
            event.preventDefault(); event.stopPropagation(); setQuery(""); setActive(0);
          } else if (options.length && (event.key === "ArrowDown" || event.key === "ArrowUp")) {
            event.preventDefault();
            setActive((current + (event.key === "ArrowDown" ? 1 : -1) + options.length) % options.length);
          } else if (event.key === "Enter" && options[current]) {
            event.preventDefault(); options[current].run();
          }
        }} />
    </label>
    {task && <div className="tool-context" title={task.title}>{english ? "For" : "当前任务"} · {task.title}</div>}
    <div ref={results} role="listbox" id={listId} aria-label={placeholder} className="tool-options">
      {options.map((option, index) => <button type="button" role="option" tabIndex={-1} aria-selected={index === current}
        id={`${listId}-${index}`} key={option.key} onClick={option.run} onPointerMove={() => setActive(index)}>
        <Icon name={option.icon} size={16} /><span>{option.label}{option.hint && <small>{option.hint}</small>}</span><Icon name="chevron" size={12} />
      </button>)}
    </div>
    {!options.length && <p className="tool-status" role="status">{english ? "No matches" : "没有找到匹配项"}</p>}
  </section>;
}

export function Toolbox(props: ToolboxProps) {
  const family = families.find(({ pages }) => pages.some(([name]) => name === props.tool));
  if (!family) return <ToolPage {...props} />;
  const english = props.language === "en";
  return <>
    <div className="tool-tabs" role="tablist" aria-label={family.name[english ? 1 : 0]}>
      {family.pages.map(([name, zh, en]) => <button type="button" role="tab" key={name} aria-selected={name === props.tool} onClick={() => name !== props.tool && props.onTool(name)}>{english ? en : zh}</button>)}
    </div>
    {/* Its own, so the switch stays where it is while the other side loads. */}
    <Suspense fallback={null}><ToolPage {...props} /></Suspense>
  </>;
}

function ToolPage(props: ToolboxProps) {
  switch (props.tool) {
    case "tools": return <Directory {...props} />;
    case "capture": return <SmartCapture {...props} />;
    case "inbox": case "reminders": case "batch": return <Inbox {...props} mode={props.tool} />;
    case "focus": return <Focus {...props} />;
    case "planner": return <div className="tool-page"><Planner {...props} /></div>;
    case "review": return <div className="tool-page"><Review {...props} /></div>;
    case "checklists": return <div className="tool-page"><Checklists {...props} /></div>;
    case "workflow": return <Workflow {...props} />;
    case "outlook": return <div className="tool-page"><Outlook {...props} /></div>;
    case "policy": return <div className="tool-page"><ReminderPolicy {...props} /></div>;
    case "protection": return <Protection {...props} />;
    case "sync": return <div className="tool-page"><Sync {...props} /></div>;
    case "updates": return <div className="tool-page"><Updates {...props} /></div>;
    case "activity": return <Activity {...props} />;
  }
}
