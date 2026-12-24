import { useEffect, useState } from "react";
import { invoke, isTauri } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { RUNTIME_VERSION } from "@todocue/shared";
import { platform } from "./platform.js";
import { workspaceRequest, type WorkspaceProps } from "./workspace.js";
import "./updates.css";

interface Release {
  latestVersion: string;
  available: boolean;
  notes: string;
  /** The release has an installer for this computer and its checksum. */
  installable: boolean;
}

type Check = "idle" | "checking" | "failed" | "invalid" | "none" | Release;
/** Downloading, then checked and waiting for the last word, then on its way. */
type Install = { step: "download"; received: number; total: number | null } | { step: "ready" } | { step: "starting" } | { step: "failed"; why: string };

const megabytes = (bytes: number) => (bytes / 1024 / 1024).toFixed(bytes < 10 * 1024 * 1024 ? 1 : 0);

export function problem(why: unknown, language: string): string {
  const en = language === "en";
  switch (why) {
    case "checksum": return en ? "The download didn’t match its published checksum and was deleted. Try again, or use the official page." : "下载的文件和官方公布的校验值对不上，已经删掉了。可以重试，或到官方发布页下载。";
    case "disk": return en ? "Couldn’t save the download. Check the free space and try again." : "下载的文件存不下来，检查一下磁盘空间再试。";
    case "backup": return en ? "Couldn’t back up your tasks first, so nothing was installed." : "更新前没能备份任务，所以没有安装。";
    case "installer": return en ? "Windows didn’t let the installer start. Use the official page instead." : "Windows 没有让安装程序启动，请到官方发布页下载安装。";
    default: return en ? "The download was interrupted. Try again later." : "下载中断了，稍后再试。";
  }
}

export function Updates(props: WorkspaceProps) {
  const en = props.language === "en";
  const supported = platform === "windows" && isTauri();
  const [check, setCheck] = useState<Check>("idle");
  const [install, setInstall] = useState<Install>();
  const [browserFailed, setBrowserFailed] = useState(false);
  const release = typeof check === "object" ? check : undefined;
  const failed = check === "invalid" || check === "failed";
  const working = install?.step === "download" || install?.step === "starting";

  useEffect(() => {
    if (!supported) return;
    const stop = listen<{ received: number; total: number | null }>("update:progress", ({ payload }) =>
      setInstall((current) => (current?.step === "download" ? { step: "download", ...payload } : current)));
    return () => void stop.then((unlisten) => unlisten());
  }, [supported]);

  async function checkNow() {
    if (!supported || check === "checking") return;
    setInstall(undefined);
    setCheck("checking");
    try {
      setCheck(await invoke<Release>("check_for_updates"));
    } catch (error) {
      setCheck(error === "invalid-release" ? "invalid" : error === "no-release" ? "none" : "failed");
    }
  }

  async function download(version: string) {
    setInstall({ step: "download", received: 0, total: null });
    try {
      await invoke("download_update", { version });
      setInstall({ step: "ready" });
    } catch (error) {
      setInstall({ step: "failed", why: problem(error, props.language) });
    }
  }

  async function start() {
    setInstall({ step: "starting" });
    try {
      // The new version changes the database; this copy is what one would go back to.
      await workspaceRequest("POST", "/backups", {}).catch(() => { throw "backup"; });
      await invoke("install_update");
    } catch (error) {
      setInstall({ step: "failed", why: problem(error, props.language) });
    }
  }

  async function openReleases() {
    setBrowserFailed(false);
    try {
      await invoke("open_release_page");
    } catch {
      setBrowserFailed(true);
    }
  }

  function status() {
    if (!supported) return en ? "Check for updates in the Windows app." : "请在 Windows 客户端中检查更新。";
    if (install?.step === "ready") return en ? "Downloaded and checked. TodoCue closes, updates and opens again." : "已下载并核对无误。安装时 TodoCue 会关闭，完成后自动打开。";
    if (install?.step === "starting") return en ? "Backing up, then installing…" : "正在备份，然后开始安装…";
    if (install?.step === "failed") return install.why;
    if (install) return `${en ? "Downloading" : "正在下载"} ${megabytes(install.received)}${install.total ? ` / ${megabytes(install.total)}` : ""} MB`;
    if (check === "checking") return en ? "Checking GitHub…" : "正在查询 GitHub…";
    if (check === "invalid") return en ? "Invalid release information. Keep using this version." : "发布信息未通过校验，请继续使用当前版本。";
    if (check === "none") return en ? "No version has been published yet." : "还没有发布过正式版。";
    if (failed) return en ? "Couldn’t reach GitHub. Keep using TodoCue and try again later." : "暂时无法查询 GitHub。可继续使用当前版本，稍后重试。";
    if (!release) return en ? "Checks GitHub only when you ask." : "只在你点击时查询 GitHub。";
    if (release.available) return en ? `Version ${release.latestVersion} is available.` : `发现新版本 ${release.latestVersion}。`;
    if (release.latestVersion === RUNTIME_VERSION) return en ? "You’re up to date." : "已是最新正式版。";
    return en ? "Your build is newer than the published release. Keep this version." : "当前版本比公开正式版更新，无需降级。";
  }
  function action() {
    if (install?.step === "ready") return <button type="button" onClick={() => void start()}>{en ? "Install and restart" : "安装并重新打开"}</button>;
    if (release?.available && release.installable) {
      return <button type="button" disabled={working} onClick={() => void download(release.latestVersion)}>
        {install?.step === "failed" ? (en ? "Try again" : "重试") : (en ? "Download and check" : "下载更新")}</button>;
    }
    return <button type="button" disabled={check === "checking"} onClick={() => void checkNow()}>
      {failed ? (en ? "Try again" : "重新检查") : (en ? "Check for updates" : "检查更新")}</button>;
  }

  return (
    <section className="updates" aria-label={en ? "Updates" : "版本更新"}>
      <div className="updates-overview">
        <span>{en ? "Installed version" : "当前版本"}</span>
        <h2>TodoCue {RUNTIME_VERSION}</h2>
        <p role={install?.step === "failed" ? "alert" : "status"}>{status()}</p>
        {install?.step === "download" && <progress aria-label={en ? "Download" : "下载进度"} {...(install.total ? { max: install.total, value: install.received } : {})} />}
        {supported && action()}
      </div>
      {release && (release.available || release.latestVersion === RUNTIME_VERSION) && (
        <details className="updates-notes" open={release.available}>
          <summary>{en ? "Release notes" : "版本说明"} · {release.latestVersion}</summary>
          <p dir="auto">{release.notes || (en ? "See GitHub for details." : "详情请查看官方发布页。")}</p>
        </details>
      )}
      <h3>{en ? "Where updates come from" : "更新从哪里来"}</h3>
      <p>{en
        ? "Only from st2020-2020/TodoCue on GitHub. Each download is compared with the SHA-256 in that release’s SHA256SUMS before it can run. Windows installers are unsigned, so Windows may still ask."
        : "只来自 GitHub 上的 st2020-2020/TodoCue。下载后先和同一版本 SHA256SUMS 里的 SHA-256 核对，一致才会运行。Windows 安装包未签名，系统可能仍会询问。"}</p>
      {supported && <button type="button" onClick={openReleases}>{en ? "Open GitHub releases ↗" : "打开官方发布页 ↗"}</button>}
      {browserFailed && <p role="alert">{en ? "Couldn’t open your browser. Copy the address:" : "未能打开浏览器，请复制地址："}</p>}
      {(!supported || browserFailed) && <code>https://github.com/st2020-2020/TodoCue/releases</code>}
      <details>
        <summary>{en ? "Installing by hand, and going back" : "手动安装与回退"}</summary>
        <ol>
          <li>{en ? "Quit TodoCue, stop the background service and back up your entire data folder. Keep the current installer." : "退出应用、停止后台服务，完整备份数据目录，并保留当前版本的安装包。"}</li>
          <li>{en ? "Choose x64 or ARM64. The smaller -online-setup.exe needs internet if WebView2 is missing. If that fails, use the full installer without -online." : "选择对应的 x64 或 ARM64 包。缺少 WebView2 时，精简包（-online-setup.exe）需要联网，失败可换用不带 -online 的完整离线包。"}</li>
          <li>{en ? "To roll back, uninstall the newer app without deleting data. Restore a copy of the pre-update backup before launching the previous verified build. Never open migrated data with older software." : "如需回退，卸载新版时保留数据，恢复升级前的备份副本后再启动已核验的原版本。不要用旧版直接打开已迁移的数据。"}</li>
        </ol>
      </details>
    </section>
  );
}
