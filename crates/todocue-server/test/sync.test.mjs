// Real runtimes, native and TypeScript, syncing with each other through a folder and through WebDAV.
// Needs `npm run build` and `cargo build --manifest-path crates/Cargo.toml --workspace --bins`.
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { after, test } from "node:test";
import { fileURLToPath } from "node:url";
import { davServer } from "../../../packages/server/test/dav-server.ts";

const root = fileURLToPath(new URL("../../..", import.meta.url));
const native = path.join(root, "crates/target/debug", process.platform === "win32" ? "todocue-runtime.exe" : "todocue-runtime");
const PASS = "窗前明月光 2027";
const dirs = [], running = new Set();
const dir = () => { const made = fs.mkdtempSync(path.join(os.tmpdir(), "todocue-sync-")); dirs.push(made); return made; };
after(() => {
  for (const child of running) child.kill();
  for (const one of dirs) try { fs.rmSync(one, { recursive: true, force: true, maxRetries: 10, retryDelay: 100 }); } catch { /* still closing */ }
});

async function until(what, check, ms = 15_000) {
  for (const end = Date.now() + ms; ; await new Promise((resolve) => setTimeout(resolve, 60))) {
    try { const found = await check(); if (found) return found; } catch (error) { if (Date.now() > end) throw error; }
    if (Date.now() > end) throw new Error(`timed out: ${what}`);
  }
}
async function computer(kind, home = dir()) {
  const env = { ...process.env, TODOCUE_NOTIFIER: "none", TODOCUE_TZ: "Asia/Shanghai", TODOCUE_HOME: home, TODOCUE_PORT: "0" };
  const child = kind === "native" ? spawn(native, ["--home", home, "--port", "0", "--until-stdin-closes"], { env, stdio: ["pipe", "ignore", "inherit"] })
    : spawn(process.execPath, ["--input-type=module", "-e", `import { startRuntime } from ${JSON.stringify(new URL("../../../packages/server/dist/index.js", import.meta.url).href)};
        const runtime = await startRuntime({ port: 0, logger: { info() {}, warn() {}, error: console.error } });
        process.stdin.resume().on("end", () => runtime.stop().then(() => process.exit()));`], { env, cwd: root, stdio: ["pipe", "ignore", "inherit"] });
  running.add(child);
  const exited = new Promise((resolve) => child.once("exit", () => { running.delete(child); resolve(); }));
  const info = await until(`${kind} runtime`, () => { const found = JSON.parse(fs.readFileSync(path.join(home, "connection.json"), "utf8")); return found.pid && running.has(child) && found; });
  const api = async (method, route, body) => {
    const reply = await fetch(`${info.baseUrl}/v1${route}`, { method, headers: { Authorization: `Bearer ${info.token}`, ...(body ? { "Content-Type": "application/json" } : {}) }, body: body && JSON.stringify(body) });
    const value = await reply.json();
    if (!reply.ok) throw Object.assign(new Error(value.error.message), { status: reply.status, reason: value.error.details?.reason });
    return value;
  };
  const titles = async () => (await api("GET", "/tasks?status=todo,done")).tasks.map((task) => task.title).sort();
  return { kind, home, api, titles, add: async (title, more) => (await api("POST", "/tasks", { title, ...more })).task,
    stop: async () => { child.stdin.end(); await exited; } };
}
const pairs = [["native", "native"], ["native", "typescript"], ["typescript", "native"]];

for (const [first, second] of pairs) test(`${first} and ${second} through a folder`, { timeout: 60_000 }, async () => {
  const place = path.join(dir(), "TodoCue");
  const [work, home] = await Promise.all([computer(first), computer(second)]);
  await work.add("合同", { attachments: [{ name: "第七条.txt", dataBase64: Buffer.from("第七条").toString("base64") }], reminderAt: "2099-01-01T09:00" });
  await home.add("家里的事");
  const connect = { kind: "folder", folder: place, passphrase: PASS };
  const snapshot = await work.api("POST", "/sync/connect", connect);
  assert.deepEqual([snapshot.kind, snapshot.place, snapshot.error, snapshot.devices.length], ["folder", place, null, 1]);
  await assert.rejects(home.api("POST", "/sync/connect", { ...connect, passphrase: "别的口令别的口令" }), { reason: "passphrase", status: 400 });
  assert.equal((await home.api("POST", "/sync/connect", connect)).devices.length, 2);
  assert.deepEqual(await home.titles(), ["合同", "家里的事"]);
  const copy = (await home.api("GET", "/tasks")).tasks.find((task) => task.title === "合同");
  const file = await home.api("GET", `/tasks/${copy.id}/attachments/${copy.attachments[0].id}`);
  assert.equal(Buffer.from(file.dataBase64, "base64").toString(), "第七条");
  // By itself from here on: a change is on its way within seconds, and the other one looks now and then.
  const task = await home.add("后来加的");
  await until("the new task", async () => { await work.api("POST", "/sync/run"); return (await work.titles()).includes("后来加的"); });
  await work.api("POST", `/tasks/${task.id}/complete`, {});
  await until("the finished task", async () => { await home.api("POST", "/sync/run"); return (await home.api("GET", `/tasks/${task.id}`)).task.status === "done"; });
  for (const entry of fs.readdirSync(place, { recursive: true, withFileTypes: true })) {
    if (entry.isFile()) assert.ok(!fs.readFileSync(path.join(entry.parentPath, entry.name)).includes("合同"), entry.name);
  }
  // A restart carries on where it was.
  await work.stop();
  await home.add("它关着的时候加的");
  await home.api("POST", "/sync/run");
  const again = await computer(first, work.home);
  await until("news after a restart", async () => (await again.titles()).includes("它关着的时候加的"), 10_000);
  const left = await again.api("POST", "/sync/disconnect");
  assert.deepEqual([left.kind, left.devices], [null, []]);
  assert.equal((await again.titles()).length, 4);
  assert.equal((await home.api("POST", "/sync/run")).devices.length, 1);
});

for (const [first, second] of pairs.slice(0, 2)) test(`${first} and ${second} through WebDAV`, { timeout: 60_000, skip: process.platform !== "win32" }, async () => {
  const dav = await davServer({ user: "me@example.com", password: "app-password" });
  try {
    const [work, home] = await Promise.all([computer(first), computer(second)]);
    const connect = { kind: "webdav", url: dav.url, user: "me@example.com", password: "app-password", passphrase: PASS };
    await assert.rejects(work.api("POST", "/sync/connect", { ...connect, password: "wrong" }), { reason: "auth" });
    await assert.rejects(work.api("POST", "/sync/connect", { ...connect, url: dav.url.replace("/dav/", "/nowhere/deep") }), { reason: "folder" });
    await assert.rejects(work.api("POST", "/sync/connect", { ...connect, url: "http://dav.example.com/" }), { reason: "address" });
    await assert.rejects(work.api("POST", "/sync/connect", { ...connect, passphrase: "短" }), { status: 400 });
    await work.add("路上想到的", { attachments: [{ name: "a.bin", dataBase64: Buffer.alloc(300_000, 7).toString("base64") }] });
    const snapshot = await work.api("POST", "/sync/connect", connect);
    assert.deepEqual([snapshot.kind, snapshot.user, snapshot.error], ["webdav", "me@example.com", null]);
    assert.ok(!JSON.stringify(snapshot).includes("app-password"));
    await home.api("POST", "/sync/connect", connect);
    assert.deepEqual(await home.titles(), ["路上想到的"]);
    assert.equal((await home.api("GET", "/tasks")).tasks[0].attachments[0].size, 300_000);
    await work.api("POST", "/sync/run");
    await home.api("POST", "/sync/run");
    await until("quiet", async () => { dav.requests.length = 0; await work.api("POST", "/sync/run"); return dav.requests.length === 1; });
    assert.deepEqual(dav.requests, ["PROPFIND /dav/TodoCue/devices/"]);
    dav.state.full = true;
    await work.add("放不下的");
    assert.equal((await work.api("POST", "/sync/run")).error.code, "full");
    dav.state.full = false;
    dav.state.status = 503;
    assert.deepEqual((await work.api("POST", "/sync/run")).error, { code: "other", detail: "HTTP 503" });
    dav.state.status = 0;
    assert.equal((await work.api("POST", "/sync/run")).error, null);
    await dav.close();
    assert.equal((await work.api("POST", "/sync/run")).error.code, "offline");
  } finally {
    await dav.close().catch(() => {});
  }
});

test("one that is taken off the list can come back, and an unknown one is not found", { timeout: 60_000 }, async () => {
  const place = path.join(dir(), "TodoCue"), connect = { kind: "folder", folder: place, passphrase: PASS };
  const [work, home] = await Promise.all([computer("native"), computer("native")]);
  await assert.rejects(work.api("POST", "/sync/connect", { ...connect, folder: path.join(place, "没有", "TodoCue") }), { reason: "folder" });
  await assert.rejects(work.api("POST", "/sync/connect", { ...connect, folder: "TodoCue" }), { reason: "folder" });
  for (const one of [work, home]) await one.api("POST", "/sync/connect", connect);
  await assert.rejects(work.api("POST", "/sync/connect", connect), { status: 409 });
  const { devices } = await work.api("POST", "/sync/run");
  await assert.rejects(work.api("DELETE", `/sync/devices/${devices[0].id}`), { status: 404 });
  assert.equal((await work.api("DELETE", `/sync/devices/${devices[1].id}`)).devices.length, 1);
  await home.add("还在用");
  await home.api("POST", "/sync/run");
  assert.equal((await work.api("POST", "/sync/run")).devices.length, 2);
  assert.deepEqual(await work.titles(), ["还在用"]);
  // Another database in place of the old one, and a vault that somebody deleted: both mend by themselves.
  await work.stop();
  for (const name of fs.readdirSync(work.home)) if (name.startsWith("todocue.sqlite")) fs.rmSync(path.join(work.home, name));
  fs.rmSync(path.join(place, "vault.json"));
  const fresh = await computer("native", work.home);
  await until("everything back", async () => (await fresh.titles()).includes("还在用"), 10_000);
  await fresh.add("新数据库里加的");
  await fresh.api("POST", "/sync/run");
  await home.api("POST", "/sync/run");
  assert.deepEqual(await home.titles(), ["新数据库里加的", "还在用"].sort());
  assert.equal((await (await computer("typescript")).api("POST", "/sync/connect", connect)).error, null);
});

test("a folder that goes away is waited for", { timeout: 60_000 }, async () => {
  const place = path.join(dir(), "TodoCue"), connect = { kind: "folder", folder: place, passphrase: PASS };
  const [work, home] = await Promise.all([computer("native"), computer("native")]);
  for (const one of [work, home]) await one.api("POST", "/sync/connect", connect);
  fs.renameSync(place, `${place}-away`);
  await work.add("断开时加的");
  assert.equal((await work.api("POST", "/sync/run")).error.code, "folder");
  fs.renameSync(`${place}-away`, place);
  assert.equal((await work.api("POST", "/sync/run")).error, null);
  await home.api("POST", "/sync/run");
  assert.deepEqual(await home.titles(), ["断开时加的"]);
});
