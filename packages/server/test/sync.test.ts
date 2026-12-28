import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { afterEach, describe, expect, it } from "vitest";
import { FakeClock, MemoryNotifier } from "@todocue/engine";
import type { SyncSnapshot, Task } from "@todocue/shared";
import { silentLogger } from "../src/logger.js";
import { startRuntime, type RunningRuntime } from "../src/runtime.js";
import { listing } from "../src/sync/storage.js";
import { Vault } from "../src/sync/vault.js";
import { davServer } from "./dav-server.js";

const cleanup: (() => unknown)[] = [];
afterEach(async () => { for (const step of cleanup.splice(0).reverse()) await step(); });
const root = () => {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "todocue-sync-"));
  cleanup.push(() => fs.rmSync(dir, { recursive: true, force: true, maxRetries: 5 }));
  return dir;
};
const PASS = "窗前明月光 2027";

interface Computer extends RunningRuntime {
  api: <T = SyncSnapshot>(method: string, route: string, body?: unknown) => Promise<T>;
  add: (title: string, more?: object) => Promise<Task>;
  titles: () => string[];
}
async function computer(home = root(), clock?: FakeClock): Promise<Computer> {
  const runtime = await startRuntime({ home, port: 0, notifier: new MemoryNotifier(), clock, logger: silentLogger });
  cleanup.push(() => runtime.stop());
  const api = async <T>(method: string, route: string, body?: unknown): Promise<T> => {
    const reply = await runtime.app.inject({ method: method as "GET", url: `/v1${route}`, headers: { authorization: `Bearer ${runtime.token}` }, ...(body === undefined ? {} : { payload: body as object }) });
    const value = reply.json() as T & { error?: { message: string; details?: { reason?: string } } };
    if (reply.statusCode >= 300) throw Object.assign(new Error(value.error!.message), { reason: value.error!.details?.reason, status: reply.statusCode });
    return value;
  };
  return { ...runtime, api, add: async (title, more) => (await api<{ task: Task }>("POST", "/tasks", { title, ...more })).task,
    titles: () => runtime.engine.listTasks({ status: ["todo", "done"] }).map((task) => task.title).sort() };
}

describe("syncing through a folder", () => {
  it("brings two computers together, encrypted, and keeps them together", async () => {
    const place = path.join(root(), "TodoCue"), [work, home] = [await computer(), await computer()];
    await work.add("只有公司知道的事", { attachments: [{ name: "合同.txt", dataBase64: Buffer.from("第七条").toString("base64") }] });
    await home.add("只有家里知道的事");
    const first = await work.api("POST", "/sync/connect", { kind: "folder", folder: place, passphrase: PASS });
    expect(first).toMatchObject({ kind: "folder", place, error: null, devices: [{ self: true }] });
    const second = await home.api("POST", "/sync/connect", { kind: "folder", folder: place, passphrase: PASS });
    expect(second.devices).toHaveLength(2);
    expect(home.titles()).toEqual(["只有公司知道的事", "只有家里知道的事"]);
    await work.api("POST", "/sync/run");
    expect(work.titles()).toEqual(home.titles());
    const copy = home.engine.listTasks().find((task) => task.attachments.length)!;
    expect(home.engine.attachments.get(copy.id, copy.attachments[0]!.id).data.toString()).toBe("第七条");
    // Nothing readable leaves the computer, and nothing secret comes back from the API.
    const stored = fs.readdirSync(place, { recursive: true, withFileTypes: true }).filter((entry) => entry.isFile()).map((entry) => fs.readFileSync(path.join(entry.parentPath, entry.name)));
    expect(stored.length).toBeGreaterThanOrEqual(4);
    for (const content of stored) expect(content.includes("公司") || content.includes("第七条") || content.includes(os.hostname())).toBe(false);
    expect(JSON.stringify(first)).not.toContain(JSON.parse(fs.readFileSync(path.join(work.paths.home, "sync.json"), "utf8")).vault.key);

    // From here on by itself: a change is sent a moment later, and only what changed.
    const all = fs.statSync(path.join(place, "devices", `${first.devices[0]!.id}.all`)).mtimeMs;
    await work.add("后来加的");
    await expect.poll(async () => { await home.api("POST", "/sync/run"); return home.titles(); }, { timeout: 9_000, interval: 400 }).toContain("后来加的");
    expect(fs.statSync(path.join(place, "devices", `${first.devices[0]!.id}.all`)).mtimeMs).toBe(all);
  }, 20_000);

  it("refuses another passphrase and a folder that is not there", async () => {
    const place = path.join(root(), "TodoCue"), [work, home] = [await computer(), await computer()];
    await expect(work.api("POST", "/sync/connect", { kind: "folder", folder: path.join(place, "没有", "TodoCue"), passphrase: PASS })).rejects.toMatchObject({ reason: "folder" });
    await expect(work.api("POST", "/sync/connect", { kind: "folder", folder: "TodoCue", passphrase: PASS })).rejects.toMatchObject({ reason: "folder" });
    await expect(work.api("POST", "/sync/connect", { kind: "folder", folder: place, passphrase: "太短" })).rejects.toMatchObject({ status: 400 });
    await work.api("POST", "/sync/connect", { kind: "folder", folder: place, passphrase: PASS });
    await expect(home.api("POST", "/sync/connect", { kind: "folder", folder: place, passphrase: `${PASS}!` })).rejects.toMatchObject({ reason: "passphrase" });
    expect(await home.api("GET", "/sync")).toMatchObject({ kind: null, place: null, devices: [] });
    await expect(work.api("POST", "/sync/connect", { kind: "folder", folder: place, passphrase: PASS })).rejects.toMatchObject({ status: 409 });
  });

  it("says so when the folder goes away, and carries on when it is back", async () => {
    const parent = root(), place = path.join(parent, "TodoCue"), [work, home] = [await computer(), await computer()];
    for (const one of [work, home]) await one.api("POST", "/sync/connect", { kind: "folder", folder: place, passphrase: PASS });
    fs.renameSync(place, `${place}-away`);
    await work.add("断开时加的");
    expect((await work.api("POST", "/sync/run")).error).toMatchObject({ code: "folder" });
    fs.renameSync(`${place}-away`, place);
    expect((await work.api("POST", "/sync/run")).error).toBeNull();
    await home.api("POST", "/sync/run");
    expect(home.titles()).toEqual(["断开时加的"]);
    // Half a file, as a cloud drive leaves it while copying: skipped now, read once it is whole.
    const file = path.join(place, "devices", fs.readdirSync(path.join(place, "devices")).find((name) => name.startsWith((work.engine && JSON.parse(fs.readFileSync(path.join(work.paths.home, "sync.json"), "utf8")).device.id) as string) && name.endsWith(".all"))!);
    await work.add("半个文件");
    fs.rmSync(file);
    await work.api("POST", "/sync/run");
    const whole = fs.readFileSync(file);
    fs.writeFileSync(file, whole.subarray(0, whole.length / 2));
    expect((await home.api("POST", "/sync/run")).error).toBeNull();
    expect(home.titles()).toEqual(["断开时加的"]);
    fs.writeFileSync(file, whole);
    await home.api("POST", "/sync/run");
    expect(home.titles()).toEqual(["半个文件", "断开时加的"]);
  });

  it("waits for the others before it calls out reminders it missed", async () => {
    const place = path.join(root(), "TodoCue"), dir = root();
    const clock = new FakeClock("2027-01-13T02:00:00Z"), later = new FakeClock("2027-01-13T02:00:00Z");
    const work = await computer(root(), clock);
    let home = await computer(dir, later);
    for (const one of [work, home]) await one.api("POST", "/sync/connect", { kind: "folder", folder: place, passphrase: PASS });
    const task = await work.add("中午吃药", { reminderAt: "2027-01-13T04:00:00Z" });
    for (const one of [work, home]) await one.api("POST", "/sync/run");
    expect(home.engine.listReminders({ status: ["pending"] })).toHaveLength(1);
    await home.stop();
    clock.advance(2 * 3_600_000 + 5_000);
    await work.scheduler.tick();
    expect((work.notifier as MemoryNotifier).delivered).toHaveLength(1);
    await work.api("POST", "/sync/run");
    // Switched on in the evening: it was seen at noon.
    later.advance(9 * 3_600_000);
    home = await computer(dir, later);
    await home.scheduler.tick();
    expect((home.notifier as MemoryNotifier).delivered).toEqual([]);
    expect(home.engine.unhandledReminders().map((item) => item.taskId)).toEqual([task.id]);
  });

  it("leaves without taking anything along, and lets another computer be taken off the list", async () => {
    const place = path.join(root(), "TodoCue"), [work, home, laptop] = [await computer(), await computer(), await computer()];
    for (const one of [work, home, laptop]) await one.api("POST", "/sync/connect", { kind: "folder", folder: place, passphrase: PASS });
    await home.add("临走前加的");
    expect(await home.api("POST", "/sync/disconnect")).toMatchObject({ kind: null, devices: [] });
    expect(home.titles()).toEqual(["临走前加的"]);
    const seen = await work.api("POST", "/sync/run");
    expect(work.titles()).toEqual(["临走前加的"]);
    expect(seen.devices).toHaveLength(2);
    const other = seen.devices.find((device) => !device.self)!;
    expect((await work.api("DELETE", `/sync/devices/${other.id}`)).devices).toHaveLength(1);
    await expect(work.api("DELETE", `/sync/devices/${seen.devices[0]!.id}`)).rejects.toMatchObject({ status: 404 });
    // It was only taken off: still switched on, it is back with its next change.
    await laptop.api("POST", "/sync/run");
    expect((await work.api("POST", "/sync/run")).devices).toHaveLength(2);
  });
});

describe("syncing through WebDAV", () => {
  it("works over the network, and names what is wrong when it does not", async () => {
    const dav = await davServer({ user: "me@example.com", password: "app-password" });
    cleanup.push(dav.close);
    const [work, home] = [await computer(), await computer()];
    const input = { kind: "webdav", url: dav.url, user: "me@example.com", password: "app-password", passphrase: PASS };
    await expect(work.api("POST", "/sync/connect", { ...input, password: "wrong" })).rejects.toMatchObject({ reason: "auth" });
    await expect(work.api("POST", "/sync/connect", { ...input, url: dav.url.replace("/dav/", "/nowhere/deep") })).rejects.toMatchObject({ reason: "folder" });
    await expect(work.api("POST", "/sync/connect", { ...input, url: "http://dav.example.com/" })).rejects.toMatchObject({ reason: "address" });
    await work.add("在路上想到的", { attachments: [{ name: "a.txt", dataBase64: "5L2g5aW9" }] });
    const snapshot = await work.api("POST", "/sync/connect", input);
    expect(snapshot).toMatchObject({ kind: "webdav", user: "me@example.com", error: null });
    expect(JSON.stringify(snapshot)).not.toContain("app-password");
    await home.api("POST", "/sync/connect", input);
    expect(home.titles()).toEqual(["在路上想到的"]);
    expect(home.engine.listTasks()[0]!.attachments).toHaveLength(1);
    // Nothing changed: one question, nothing sent or fetched.
    await work.api("POST", "/sync/run");
    dav.requests.length = 0;
    await work.api("POST", "/sync/run");
    expect(dav.requests).toEqual(["PROPFIND /dav/TodoCue/devices/"]);
    dav.state.full = true;
    await work.add("放不下的");
    expect((await work.api("POST", "/sync/run")).error?.code).toBe("full");
    dav.state.full = false;
    dav.state.status = 503;
    expect((await work.api("POST", "/sync/run")).error).toEqual({ code: "other", detail: "HTTP 503" });
    dav.state.status = 0;
    expect((await work.api("POST", "/sync/run")).error).toBeNull();
    await dav.close();
    expect((await home.api("POST", "/sync/run")).error?.code).toBe("offline");
  }, 20_000);

  it("reads the listings different servers write", () => {
    const nutstore = `<?xml version="1.0" encoding="UTF-8" standalone="no"?><d:multistatus xmlns:d="DAV:" xmlns:s="http://ns.jianguoyun.com"><d:response><d:href>/dav/TodoCue/devices/</d:href><d:propstat><d:prop><d:getetag></d:getetag><d:resourcetype><d:collection/></d:resourcetype></d:prop></d:propstat></d:response><d:response><d:href>/dav/TodoCue/devices/0011223344556677.all</d:href><d:propstat><d:prop><d:getetag>fXaq-3</d:getetag><d:getlastmodified>Wed, 13 Jan 2027 02:00:00 GMT</d:getlastmodified><d:resourcetype/></d:prop></d:propstat></d:response></d:multistatus>`;
    expect(listing(nutstore)).toEqual([{ name: "0011223344556677.all", tag: "fXaq-3", modified: Date.UTC(2027, 0, 13, 2) }]);
    const apache = `<?xml version="1.0"?>\n<multistatus xmlns="DAV:">\n<response xmlns:lp1="DAV:">\n<href>/x/a%20b.new</href><lp1:getetag>"5-&amp;"</lp1:getetag><lp1:getcontentlength>5</lp1:getcontentlength></response></multistatus>`;
    expect(listing(apache)).toEqual([{ name: "a b.new", tag: "\"5-&\"", modified: 0 }]);
  });
});

describe("the vault", () => {
  it("opens with its own passphrase only, and only under the path it was sealed for", () => {
    const { vault, file } = Vault.create(PASS);
    const again = Vault.open(file, PASS);
    const sealed = vault.seal("devices/a.all", Buffer.from("内容"));
    expect(again.unseal("devices/a.all", sealed)?.toString()).toBe("内容");
    expect(again.unseal("devices/b.all", sealed)).toBeNull();
    expect(again.unseal("devices/a.all", sealed.subarray(0, -1))).toBeNull();
    expect(again.fileName("abc")).toBe(vault.fileName("abc"));
    expect(() => Vault.open(file, "别的口令别的口令")).toThrow("wrong passphrase");
    expect(() => Vault.open(Buffer.from(file.toString().replace('"format": 1', '"format": 2')), PASS)).toThrow("format 2");
  });
});
