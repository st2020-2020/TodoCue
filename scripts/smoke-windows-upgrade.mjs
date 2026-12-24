import assert from "node:assert/strict";
import fs from "node:fs/promises";
import os from "node:os";
import path from "node:path";
import { execFile, spawn } from "node:child_process";
import { createHash } from "node:crypto";
import { promisify } from "node:util";

// node scripts/smoke-windows-upgrade.mjs OLD-setup.exe NEW-setup.exe
// Really installs an earlier version (up to 0.10.3 the runtime was Node), puts data in it, installs
// the new one over it and uninstalls. Own app and data directories; only for a PC or test account
// without TodoCue, like smoke-windows-install.mjs.
const [older, newer] = process.argv.slice(2).map(file => path.resolve(file));
const temporary = await fs.mkdtemp(path.join(os.tmpdir(), "todocue-upgrade-smoke-"));
const app = path.join(temporary, "app"), home = path.join(temporary, "旧 数据");
const cli = path.join(app, "todocue-cli.exe"), shim = path.join(home, "bin/todocue.exe");
const exec = promisify(execFile);
const env = { ...process.env, TODOCUE_HOME: home };
const run = async (file, args, timeout = 60_000) => (await exec(file, args, { env, windowsHide: true, timeout, maxBuffer: 1 << 26 })).stdout;
const command = async (...args) => JSON.parse(await run(shim, ["--json", ...args]));
const present = file => fs.access(file).then(() => true, () => false);
const wait = ms => new Promise(resolve => setTimeout(resolve, ms));
const until = async (what, check, limit = 40_000) => {
  for (const end = Date.now() + limit; Date.now() < end; await wait(200)) if (await check().catch(() => false)) return;
  throw new Error(`Timed out: ${what}`);
};
const hash = async file => createHash("sha256").update(await fs.readFile(file)).digest("hex");
const install = async file => { const started = Date.now(); await run(file, ["/S", `/D=${app}`], 300_000); return ((Date.now() - started) / 1000).toFixed(0); };
const pass = text => console.log(`PASS ${text}`);
/** Everything a user would miss. `sizes` and paths included. */
const data = async () => {
  const { exportedAt, runtimeVersion, ...all } = await command("export");
  return JSON.parse(JSON.stringify(all));
};
let gui, agent;
const openApp = async () => {
  gui = spawn(path.join(app, "todocue-desktop.exe"), ["--home", home, "--background"], { env, cwd: os.tmpdir(), stdio: "ignore" });
  await until("the app reaches its runtime", async () => (await command("context")).runtimeVersion);
};
const closeApp = () => new Promise(resolve => { gui.once("exit", resolve); gui.kill(); gui = undefined; });
try {
  console.log(`installed ${path.basename(older)} in ${await install(older)}s`);
  console.log(`     its runtime: ${await present(path.join(app, "runtime/bin/node.exe")) ? "Node" : "native"}`);
  await openApp();
  await closeApp();
  await fs.writeFile(path.join(temporary, "附件.txt"), "keep me");
  const { task } = await command("add", "旧版里的任务", "--at", "2031-05-06 09:30", "--remind", "2031-05-06 09:20", "--priority", "high", "--notes", "备注", "--attach", path.join(temporary, "附件.txt"));
  await command("add", "每天站会", "--repeat", "daily", "--time", "09:30");
  await command("done", (await command("add", "做完的", "--date", "today")).task.id);
  await command("periodic", "add", "喝水", "--every", "1h", "--between", "09:00-18:00");
  const port = 40_000 + Math.floor(Math.random() * 5000);
  await command("service", "install", "--port", String(port));
  const before = await data(), oldShim = await hash(shim);
  pass(`older version set up on port ${port} with ${before.tasks.length} tasks, a series, a habit and an attachment`);

  // An agent keeps the old command open across the upgrade.
  agent = spawn(shim, ["mcp"], { env, stdio: ["pipe", "ignore", "ignore"] });
  await wait(1500);
  const seconds = await install(newer);
  await until("the new runtime answers", async () => (await fetch(`http://127.0.0.1:${port}/v1/health`)).ok, 10_000);
  const doctor = await command("doctor");
  assert.match(JSON.stringify(doctor), /Rust runtime/);
  assert.deepEqual(await data(), before);
  assert.notEqual(await hash(shim), oldShim);
  assert.equal(await hash(shim), await hash(cli));
  pass(`installed over it in ${seconds}s: same data, same port, native runtime, updated command`);
  console.log(`     left of the Node runtime: ${await present(path.join(app, "runtime")) ? (await fs.readdir(path.join(app, "runtime"), { recursive: true })).length : 0} files`);

  await openApp();
  await until("the app finishes setup", async () => (await fs.readFile(path.join(home, "logs/desktop-bootstrap.log"), "utf8")) === "Runtime setup succeeded" && JSON.parse(await fs.readFile(path.join(home, "desktop-setup.json"), "utf8")).runtime === "native");
  assert.equal(JSON.parse(await fs.readFile(path.join(home, "windows-runtime.json"), "utf8")).port, port);
  const { task: edited } = await command("edit", task.id, "--title", "新版改过");
  assert.deepEqual([edited.title, edited.attachments.length, edited.reminderAt], ["新版改过", 1, task.reminderAt]);
  await closeApp();
  // The agent closes: the next start of the app removes what it had in use.
  agent.stdin.end();
  await new Promise(resolve => agent.once("exit", resolve));
  agent = undefined;
  await openApp();
  await until("the rest of the Node runtime is removed", async () => !(await present(path.join(app, "runtime"))), 10_000);
  await closeApp();
  pass("the new app opens the same data and keeps the port");

  await run(path.join(app, "uninstall.exe"), ["/S"], 180_000);
  await until("the program files are gone", async () => !(await present(cli)));
  assert.equal(await present(path.join(app, "todocue-runtime.exe")), false);
  assert.deepEqual([await present(shim), await present(path.join(home, "todocue.sqlite"))], [false, true]);
  const { stdout } = await exec("powershell.exe", ["-NoProfile", "-Command", "[Environment]::GetEnvironmentVariable('Path','User')"]);
  assert(!stdout.toLowerCase().includes(temporary.toLowerCase()), "PATH entry left");
  pass("uninstall removes the program and keeps the data");
} finally {
  gui?.kill(); agent?.stdin.end();
  if (await present(path.join(app, "uninstall.exe"))) await run(path.join(app, "uninstall.exe"), ["/S"], 180_000).catch(error => console.error("Cleanup:", error.message));
  console.log(`data left for inspection in ${temporary}`);
}
