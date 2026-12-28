import { useCallback, useEffect, useRef, useState, type FormEvent, type ReactNode } from "react";
import type { ConnectSyncInput, SyncDevice, SyncErrorCode, SyncSnapshot } from "@todocue/shared";
import { client, native, pickFolder } from "./bridge.js";
import { describeError } from "./errors.js";
import { Icon } from "./icons.js";
import { ago, deviceNote, syncMood, syncProblem, syncTitle } from "./syncText.js";
import type { WorkspaceProps } from "./workspace.js";
import "./sync.css";

const LOOK_MS = 2500;

/** Several computers, one list: through the person's own cloud drive or WebDAV server, encrypted before it leaves. */
export function Sync({ language, refresh }: WorkspaceProps) {
  const text = (zh: string, en: string) => (language === "en" ? en : zh);
  const [sync, setSync] = useState<SyncSnapshot>();
  const [busy, setBusy] = useState(false);
  const [message, setMessage] = useState<string | null>(null);
  const [leaving, setLeaving] = useState(false);
  const [removing, setRemoving] = useState<SyncDevice | null>(null);
  const alive = useRef(true);
  const load = useCallback(() => client.sync().then((value) => { if (alive.current) setSync(value); }, () => {}), []);
  useEffect(() => {
    alive.current = true;
    void load();
    const timer = setInterval(() => { if (!document.hidden) void load(); }, LOOK_MS);
    return () => { alive.current = false; clearInterval(timer); };
  }, [load]);

  async function perform(action: () => Promise<SyncSnapshot>): Promise<boolean> {
    setBusy(true);
    setMessage(null);
    try {
      setSync(await action());
      refresh();
      return true;
    } catch (error) {
      const reason = (error as { details?: { reason?: SyncErrorCode } }).details?.reason;
      setMessage(reason ? syncProblem(reason, describeError(error, language), language) : describeError(error, language));
      return false;
    } finally {
      setBusy(false);
    }
  }

  if (!sync) return <p role="status" className="tool-status">{text("正在读取…", "Loading…")}</p>;
  if (!sync.kind) {
    return (
      <div className="sync">
        <section className="sync-hero">
          <Route working={busy} />
          <h2>{text("几台电脑，同一份待办", "One list on all your computers")}</h2>
          <p>{text("用你自己的网盘传递。内容离开电脑前先加密，网盘也看不到。", "Carried by your own cloud drive, and encrypted before it leaves this computer.")}</p>
        </section>
        <Connect language={language} sync={sync} busy={busy} message={message} onConnect={(input) => perform(() => client.connectSync(input))} />
      </div>
    );
  }
  const mood = syncMood({ ...sync, working: sync.working || busy });
  return (
    <div className="sync">
      <section className={`sync-hero is-${mood}`} aria-live="polite">
        <Route working={mood === "working"} failed={mood === "failed"} />
        <h2>{syncTitle({ ...sync, working: sync.working || busy }, language)}</h2>
        <p>{mood === "failed" ? syncProblem(sync.error!.code, sync.error!.detail, language)
          : mood === "alone" ? text("在另一台电脑上选同一个位置、填同一个口令就行。", "On the other computer, choose the same place and enter the same passphrase.")
          : sync.lastAt ? text(`上次同步：${ago(sync.lastAt, language)}`, `Last synced ${ago(sync.lastAt, language)}`) : ""}</p>
        {sync.waitingFiles > 0 && <p>{text(`还有 ${sync.waitingFiles} 个附件在路上`, `${sync.waitingFiles} attachments still on their way`)}</p>}
        <button type="button" className="sync-main" disabled={busy} onClick={() => void perform(() => client.runSync())}>
          <Icon name="repeat" size={15} />{text("立即同步", "Sync now")}
        </button>
      </section>
      <section className="sync-card" aria-label={text("电脑", "Computers")}>
        <ul>
          {sync.devices.map((device) => (
            <li key={device.id}>
              <Icon name="laptop" size={18} />
              <span><b>{device.name}</b><small className={device.clockAhead ? "is-wrong" : ""}>{deviceNote(device, language)}</small></span>
              {!device.self && <button type="button" className="icon-button" disabled={busy} onClick={() => setRemoving(device)}
                aria-label={text(`移除 ${device.name}`, `Remove ${device.name}`)} title={text("从列表移除", "Remove from the list")}><Icon name="close" size={12} /></button>}
            </li>
          ))}
        </ul>
        {removing && <Ask onNo={() => setRemoving(null)} busy={busy} no={text("算了", "Cancel")} yes={text("移除", "Remove")}
          onYes={() => void perform(() => client.removeSyncDevice(removing.id)).then(() => setRemoving(null))}>
          {text(`移除 ${removing.name}？它的任务还在，只是不再列出来。那台电脑如果还开着同步，会自己回来。`, `Remove ${removing.name}? Its tasks stay. If it still syncs, it will be back.`)}
        </Ask>}
      </section>
      <section className="sync-card">
        <div className="sync-place"><Icon name={sync.kind === "folder" ? "folder" : "cloud"} size={18} /><span><b>{sync.kind === "folder" ? text("网盘文件夹", "Cloud folder") : "WebDAV"}</b><small>{sync.place}{sync.user && <><br />{sync.user}</>}</small></span></div>
        {leaving ? <Ask onNo={() => setLeaving(false)} busy={busy} no={text("继续同步", "Keep syncing")} yes={text("停止", "Stop")}
          onYes={() => void perform(() => client.disconnectSync()).then(() => setLeaving(false))}>
          {text("停止后，这台电脑的任务都还在，其他电脑也不受影响，只是不再互通。", "The tasks on this computer stay, and so do those on the others. They just stop following each other.")}
        </Ask> : <button type="button" className="sync-quiet" onClick={() => setLeaving(true)}>{text("在这台电脑上停止同步", "Stop syncing on this computer")}</button>}
      </section>
      {message && <p role="alert" className="sync-message">{message}</p>}
      <p className="sync-note">{text("会同步：任务、重复规则、步骤、附件、手动排序、模板和回收站。习惯提醒、专注计时和设置，各台电脑自己管自己的。", "Synced: tasks, repeat rules, steps, attachments, your own order, templates and the Trash. Habits, the focus timer and settings stay with each computer.")}</p>
    </div>
  );
}

function Ask({ children, yes, no, busy, onYes, onNo }: { children: ReactNode; yes: string; no: string; busy: boolean; onYes: () => void; onNo: () => void }) {
  return (
    <div className="sync-ask" role="group">
      <p>{children}</p>
      <div><button type="button" autoFocus disabled={busy} onClick={onNo}>{no}</button><button type="button" className="is-serious" disabled={busy} onClick={onYes}>{yes}</button></div>
    </div>
  );
}

/** Two computers and the cloud between them; a dot runs along the line while something is carried. */
function Route({ working, failed = false }: { working: boolean; failed?: boolean }) {
  const laptop = (x: number) => <path className="sync-laptop" d={`M${x + 7} 58h26a4 4 0 0 1 4 4v18h-34v-18a4 4 0 0 1 4-4ZM${x} 85h40`} />;
  return (
    <svg className={`sync-route ${working ? "is-working" : ""} ${failed ? "is-failed" : ""}`} viewBox="0 0 200 92" aria-hidden="true">
      <path className="sync-line" d="M34 50C38 32 52 24 72 22M128 22c20 2 34 10 38 28" />
      <path className="sync-cloud" d="M86 38a11 11 0 0 1-1.6-21.9A15 15 0 0 1 113.3 13a12.6 12.6 0 0 1-1 25z" />
      {laptop(12)}{laptop(148)}
      <circle className="sync-dot" r="3.5" />
    </svg>
  );
}

function Connect({ language, sync, busy, message, onConnect }: {
  language: string; sync: SyncSnapshot; busy: boolean; message: string | null; onConnect: (input: ConnectSyncInput) => Promise<boolean>;
}) {
  const text = (zh: string, en: string) => (language === "en" ? en : zh);
  const [kind, setKind] = useState<"folder" | "webdav">(sync.suggestions.length ? "folder" : "webdav");
  const [folder, setFolder] = useState(sync.suggestions[0]?.folder ?? "");
  const [url, setUrl] = useState("https://dav.jianguoyun.com/dav/");
  const [user, setUser] = useState("");
  const [password, setPassword] = useState("");
  const [passphrase, setPassphrase] = useState("");
  const [shown, setShown] = useState(false);
  const short = passphrase.length > 0 && passphrase.length < 8;
  const complete = passphrase.length >= 8 && (kind === "folder" ? !!folder.trim() : !!url.trim() && !!user.trim() && !!password);
  function submit(event: FormEvent) {
    event.preventDefault();
    if (complete && !busy) void onConnect(kind === "folder" ? { kind, folder, passphrase } : { kind, url, user, password, passphrase });
  }
  return (
    <form className="sync-form" onSubmit={submit}>
      <div className="sync-kinds" role="radiogroup" aria-label={text("放在哪里", "Where")}>
        {([["folder", "folder", text("网盘文件夹", "Cloud folder"), text("OneDrive 等装在电脑上的网盘", "OneDrive and other drives on this computer")],
          ["webdav", "cloud", "WebDAV", text("坚果云、NAS、Nextcloud", "Nutstore, a NAS, Nextcloud")]] as const).map(([value, icon, name, hint]) => (
          <button key={value} type="button" role="radio" aria-checked={kind === value} onClick={() => setKind(value)}>
            <Icon name={icon} size={20} /><b>{name}</b><small>{hint}</small>
          </button>
        ))}
      </div>
      <div className="sync-card">
        {kind === "folder" ? (
          <label className="sync-field"><span>{text("文件夹", "Folder")}</span>
            <div><input type="text" spellCheck={false} autoComplete="off" value={folder} onChange={(event) => setFolder(event.target.value)} placeholder={text("网盘里的一个文件夹", "A folder inside your cloud drive")} />
              {native && <button type="button" onClick={() => void pickFolder().then((picked) => { if (picked) setFolder(picked); }).catch(() => {})}>{text("选择…", "Choose…")}</button>}</div>
            {sync.suggestions.length > 0 && <div className="sync-found">{sync.suggestions.map((item) => (
              <button key={item.folder} type="button" aria-pressed={folder === item.folder} onClick={() => setFolder(item.folder)}>{item.name}</button>
            ))}</div>}
          </label>
        ) : (
          <>
            <label className="sync-field"><span>{text("地址", "Address")}</span><input type="text" spellCheck={false} autoComplete="off" value={url} onChange={(event) => setUrl(event.target.value)} placeholder="https://" /></label>
            <label className="sync-field"><span>{text("账号", "User name")}</span><input type="text" spellCheck={false} autoComplete="off" value={user} onChange={(event) => setUser(event.target.value)} /></label>
            <label className="sync-field"><span>{text("应用密码", "App password")}</span><input type="password" autoComplete="new-password" value={password} onChange={(event) => setPassword(event.target.value)} />
              <small>{text("坚果云在「账户信息 › 安全选项 › 第三方应用管理」里生成。", "Create one in your service’s security settings.")}</small></label>
          </>
        )}
        <label className="sync-field"><span>{text("同步口令", "Passphrase")}</span>
          <div><input type={shown ? "text" : "password"} autoComplete="new-password" spellCheck={false} aria-invalid={short} value={passphrase} onChange={(event) => setPassphrase(event.target.value)} />
            <button type="button" aria-pressed={shown} onClick={() => setShown((value) => !value)}>{shown ? text("隐藏", "Hide") : text("显示", "Show")}</button></div>
          <small className={short ? "is-wrong" : ""}>{short ? text("至少 8 个字符。", "At least 8 characters.")
            : text("第一台电脑自己定，其他电脑填同一个。忘了没有办法找回，请记下来。", "Make one up on the first computer and use the same on the others. It can’t be recovered, so write it down.")}</small></label>
      </div>
      {message && <p role="alert" className="sync-message">{message}</p>}
      <button type="submit" className="sync-main" disabled={!complete || busy}>{busy ? text("正在连接…", "Connecting…") : text("开始同步", "Start syncing")}</button>
    </form>
  );
}
