import { createHash, randomBytes } from "node:crypto";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { SyncStore, isLocalHost, type SyncRecords, type TaskEngine } from "@todocue/engine";
import { TodoCueError, type ConnectSyncInput, type SyncDevice, type SyncSnapshot } from "@todocue/shared";
import { readJsonFile, writeSecretJson } from "../config.js";
import { FolderStorage, WebDavStorage, type SyncStorage } from "./storage.js";
import { SyncError, Vault } from "./vault.js";

/**
 * Carries the engine's sync records between computers through a folder or a WebDAV server
 * (`docs/design/sync.md`). A computer only ever writes files of its own, so no two write the same
 * one: `<id>.all` has everything it knows, `<id>.new` what it changed since. crates/todocue-server
 * reads and writes the same files.
 */
export const SYNC_FILE = "sync.json";
const FORMAT = 1;
const MINUTE = 60_000, DAY = 86_400_000;
/** Changes usually come in twos and threes: wait for the last one. */
const SETTLE_MS = 3_000;
const POLL_MS = { folder: 15_000, webdav: 60_000 } as const;
const RETRY_MS = [30_000, MINUTE, 2 * MINUTE, 5 * MINUTE];
/** `.new` is folded into `.all` when it holds this many records, or after this long. */
const FOLD_AT = 300, FOLD_AFTER_MS = 7 * DAY;
/** An attachment nobody mentions is removed after this long; before, it may be from somebody not heard yet. */
const FORGET_FILE_MS = 30 * DAY;
/** Late reminders wait this long for news that they were already seen elsewhere. */
const FIRST_MS = 12_000;
/** Whoever asked for a round sees how it went, unless it takes longer than this. */
const PATIENCE_MS = 10_000;
const CLOCK_AHEAD_MS = 5 * MINUTE;
const OWN = /^([0-9a-f]{16})\.(all|new)$/;

interface Saved {
  device: { id: string; host: string };
  kind?: "folder" | "webdav";
  folder?: string;
  url?: string;
  user?: string;
  password?: string;
  /** With the vault.json it came from, to put back if somebody deletes it. */
  vault?: { id: string; key: string; file: string };
  /** What `.all` covers and when it was written; what `.new` last held. */
  base?: { rev: number; at: number };
  sent?: string;
}
interface DeviceFile {
  format: number;
  device: { id: string; name: string };
  at: string;
  /** It stopped syncing; what it knew stays. */
  left?: true;
  records: SyncRecords;
}

export interface SyncerOptions {
  engine: TaskEngine;
  home: string;
  log?: (message: string) => void;
  /** Tests: the name of this computer, and how long to wait before sending. */
  host?: string;
  settleMs?: number;
}

export class Syncer {
  private saved: Saved;
  private readonly store: SyncStore;
  private readonly host: string;
  private storage: SyncStorage | null = null;
  private vault: Vault | null = null;
  private seen = new Map<string, string>();
  private devices = new Map<string, Omit<SyncDevice, "self" | "clockAhead"> & { left: boolean; ahead: boolean }>();
  private uploaded: Set<string> | null = null;
  private waitingFiles = 0;
  private vaultSeen = 0;
  private lastAt: string | null = null;
  private error: SyncSnapshot["error"] = null;
  private failures = 0;
  private running: Promise<void> | null = null;
  private again = false;
  /** Something here may not have been sent yet. */
  private dirty = true;
  private timer: NodeJS.Timeout | null = null;
  private due = Infinity;
  private stopped = false;
  private unsubscribe: () => void;

  constructor(private readonly options: SyncerOptions) {
    this.store = new SyncStore(options.engine);
    this.host = options.host ?? os.hostname();
    this.saved = this.load();
    this.connectStorage();
    this.unsubscribe = options.engine.onEvent(({ type }) => {
      this.dirty = true;
      if (this.storage && !this.running && type !== "runtime.started" && type !== "day.changed") this.schedule(options.settleMs ?? SETTLE_MS);
      else if (this.running) this.again = true;
    });
  }

  private get file() {
    return path.join(this.options.home, SYNC_FILE);
  }
  private load(): Saved {
    const saved = readJsonFile<Saved>(this.file);
    // A data directory copied to another computer brings this file along: that one needs a name of its own.
    if (saved?.device?.id && saved.device.host === this.host) return saved;
    const { base: _base, sent: _sent, ...rest } = saved ?? ({} as Saved);
    return { ...rest, device: { id: randomBytes(8).toString("hex"), host: this.host } };
  }
  private save(): void {
    writeSecretJson(this.file, this.saved);
  }
  private connectStorage(): void {
    const { kind, folder, url, user, password, vault } = this.saved;
    this.storage = !vault ? null : kind === "folder" && folder ? new FolderStorage(folder) : kind === "webdav" && url ? new WebDavStorage(url, user ?? "", password ?? "") : null;
    this.vault = this.storage && vault ? new Vault(vault.id, Buffer.from(vault.key, "base64")) : null;
  }

  // ---- what the API offers -------------------------------------------------------------------

  /** Resolves once the others were heard, or after a while without an answer. */
  heard(): Promise<void> {
    return this.fresh(FIRST_MS);
  }
  /** A round that starts now: the one under way may have missed the latest change. */
  async fresh(patience = PATIENCE_MS): Promise<void> {
    if (!this.storage) return;
    let timer: NodeJS.Timeout | undefined;
    const round = (this.running ?? Promise.resolve()).then(() => this.run());
    await Promise.race([round, new Promise<void>((resolve) => { timer = setTimeout(resolve, patience); })]);
    clearTimeout(timer);
  }
  async stop(): Promise<void> {
    this.stopped = true;
    this.unsubscribe();
    if (this.timer) clearTimeout(this.timer);
    await this.running;
  }

  snapshot(): SyncSnapshot {
    const { kind, folder, url, user, device } = this.saved;
    const on = this.storage !== null;
    const others = [...this.devices.values()].filter((item) => !item.left && item.id !== device.id)
      .map(({ left: _left, ahead, ...item }) => ({ ...item, self: false, clockAhead: ahead })).sort((a, b) => a.name.localeCompare(b.name));
    return {
      kind: on ? kind! : null, place: on ? (folder ?? url ?? null) : null, user: on ? user || null : null,
      working: this.running !== null, lastAt: this.lastAt, error: this.error, waitingFiles: this.waitingFiles,
      devices: on ? [{ id: device.id, name: this.host, at: this.lastAt, self: true, clockAhead: false }, ...others] : [],
      suggestions: on ? [] : cloudFolders(),
    };
  }

  async connect(input: ConnectSyncInput): Promise<void> {
    if (this.storage) throw TodoCueError.invalidState("Syncing is already on");
    const place = input.kind === "folder" ? { kind: input.kind, folder: folderOf(input.folder) }
      : { kind: input.kind, url: addressOf(input.url), user: input.user, password: input.password };
    const storage = place.kind === "folder" ? new FolderStorage(place.folder!) : new WebDavStorage(place.url!, place.user!, place.password!);
    let vault: Vault, file: Buffer;
    try {
      await storage.prepare();
      ({ vault, file } = await unlock(storage, input.passphrase));
    } catch (error) {
      throw refused(error);
    }
    this.store.reset();
    this.saved = { device: this.saved.device, ...place, vault: { id: vault.id, key: vault.key.toString("base64"), file: file.toString("base64") } };
    this.save();
    this.forget();
    this.connectStorage();
    // The first one can take minutes when there are many attachments; it goes on by itself.
    await this.fresh();
  }

  async disconnect(): Promise<void> {
    if (!this.storage) return;
    await this.running;
    await this.run();
    const { storage } = this;
    try {
      // The others keep what this one knew; it only leaves their list.
      if (!this.error) {
        await storage.write(this.path("all"), this.seal("all", this.store.records().records, true));
        await storage.remove(this.path("new"));
      }
    } catch (error) {
      this.options.log?.(`sync: could not say goodbye (${(error as Error).message})`);
    }
    if (this.timer) clearTimeout(this.timer);
    this.saved = { device: this.saved.device };
    this.save();
    this.store.reset();
    this.forget();
    this.connectStorage();
  }

  /** Take a computer that is not coming back off the list. */
  async removeDevice(id: string): Promise<void> {
    if (!this.storage || id === this.saved.device.id || !this.devices.has(id)) throw TodoCueError.notFound("device", id);
    try {
      // What it knew is in this computer's records by now; make sure it is also in this one's file.
      await this.running;
      await this.run();
      if (this.error) throw new SyncError(this.error.code, this.error.detail);
      await this.writeAll();
      for (const part of ["all", "new"]) await this.storage.remove(`devices/${id}.${part}`);
    } catch (error) {
      throw refused(error);
    }
    this.devices.delete(id);
  }

  private forget(): void {
    this.dirty = true;
    this.seen.clear();
    this.devices.clear();
    this.uploaded = null;
    this.waitingFiles = 0;
    this.vaultSeen = 0;
    this.lastAt = null;
    this.error = null;
    this.failures = 0;
  }

  // ---- one round -----------------------------------------------------------------------------

  /** Joins a round that is under way. */
  run(): Promise<void> {
    if (this.stopped || !this.storage) return Promise.resolve();
    if (this.timer) clearTimeout(this.timer);
    this.timer = null;
    this.due = Infinity;
    return (this.running ??= this.round().finally(() => {
      this.running = null;
      const kind = this.saved.kind ?? "folder";
      if (this.storage) this.schedule(this.error ? RETRY_MS[Math.min(this.failures - 1, RETRY_MS.length - 1)]! : this.again ? this.options.settleMs ?? SETTLE_MS : POLL_MS[kind]);
      this.again = false;
    }));
  }
  private schedule(delay: number): void {
    if (this.stopped || Date.now() + delay >= this.due) return;
    if (this.timer) clearTimeout(this.timer);
    this.due = Date.now() + delay;
    this.timer = setTimeout(() => void this.run(), delay);
    this.timer.unref?.();
  }

  private async round(): Promise<void> {
    const me = this.saved.device.id, storage = this.storage!;
    let heard: { records: SyncRecords; done: () => void }[] = [];
    let failure: unknown = null;
    let listed: { name: string; tag: string }[] = [];
    const { dirty } = this;
    this.dirty = false;
    try {
      listed = await storage.list("devices");
      heard = await this.listen(listed);
    } catch (error) {
      failure = error;
    }
    if (this.stopped || !this.options.engine.db.open) return;
    // Another database in place of the one that was sent from: what it has is not known out there.
    if (this.saved.base && this.store.rev() === 0) delete this.saved.base;
    const quiet = !failure && !heard.length && !dirty && !this.waitingFiles && listed.some((item) => item.name === `${me}.all`);
    try {
      // Also without an answer: what changed here must be noted while it is known when.
      if (!quiet) {
        const { wanted, held } = this.store.exchange(me, heard.map((item) => item.records));
        for (const item of heard) item.done();
        if (failure) throw failure;
        await this.carryFiles(wanted, held);
        await this.publish(listed);
      }
      await this.keepVault();
      this.lastAt = new Date().toISOString();
      this.error = null;
      this.failures = 0;
    } catch (error) {
      this.dirty = true;
      this.failures++;
      const { code, message } = error instanceof SyncError ? error : { code: "other" as const, message: (error as Error).message };
      if (this.error?.code !== code) this.options.log?.(`sync failed: ${code} (${message})`);
      this.error = { code, detail: message };
    }
  }

  /** Files of other computers that are new or have changed. */
  private async listen(listed: { name: string; tag: string }[]) {
    const heard: { records: SyncRecords; done: () => void }[] = [];
    let strange = 0;
    const known = new Set<string>();
    for (const { name, tag } of listed) {
      const [, id, part] = OWN.exec(name) ?? [];
      if (!id || id === this.saved.device.id) continue;
      known.add(id);
      if (this.seen.get(name) === tag) continue;
      const file = `devices/${name}`;
      const sealed = await this.storage!.read(file);
      const plain = sealed && this.vault!.unseal(file, sealed);
      // Half copied by the cloud drive, most likely: it is read again next time.
      if (!plain) { if (sealed) strange++; continue; }
      const content = JSON.parse(plain.toString("utf8")) as DeviceFile;
      if (content.format > FORMAT) throw new SyncError("newer", `format ${content.format}`);
      const before = this.devices.get(id);
      const at = before?.at && before.at > content.at ? before.at : content.at;
      this.devices.set(id, { id, name: content.device.name, at, left: part === "all" ? content.left === true : before?.left ?? false, ahead: Date.parse(content.at) > Date.now() + CLOCK_AHEAD_MS });
      heard.push({ records: content.records, done: () => this.seen.set(name, tag) });
    }
    for (const id of this.devices.keys()) if (!known.has(id)) this.devices.delete(id);
    if (strange && !heard.length && !this.devices.size && !this.saved.base) throw new SyncError("passphrase", "the other computers use another passphrase");
    return heard;
  }

  private async carryFiles(wanted: { id: string; sha256: string }[], held: { id: string; sha256: string }[]): Promise<void> {
    if (held.length && !this.uploaded) this.uploaded = new Set((await this.storage!.list("files")).map((item) => item.name));
    for (const { id, sha256 } of held) {
      const name = this.vault!.fileName(sha256);
      if (this.uploaded!.has(name)) continue;
      const content = this.store.content(id);
      if (content) await this.storage!.write(`files/${name}`, this.vault!.seal(`files/${name}`, content));
      this.uploaded!.add(name);
    }
    let left = 0;
    for (const { id, sha256 } of wanted) {
      const file = `files/${this.vault!.fileName(sha256)}`;
      const sealed = await this.storage!.read(file);
      const content = sealed && this.vault!.unseal(file, sealed);
      if (!content || createHash("sha256").update(content).digest("hex") !== sha256 || !this.store.store(id, content)) left++;
    }
    this.waitingFiles = left;
  }

  private async publish(listed: { name: string }[]): Promise<void> {
    const me = this.saved.device.id, { base } = this.saved;
    const recent = base && listed.some((item) => item.name === `${me}.all`) ? this.store.records(base.rev, me) : null;
    if (!recent || recent.count >= FOLD_AT || (Date.now() - base!.at > FOLD_AFTER_MS && recent.rev > base!.rev)) return this.writeAll();
    const sent = createHash("sha256").update(JSON.stringify(recent.records)).digest("hex");
    if (recent.count === 0 || sent === this.saved.sent) return;
    await this.storage!.write(this.path("new"), this.seal("new", recent.records));
    this.saved.sent = sent;
    this.save();
  }
  private async writeAll(): Promise<void> {
    const { records, rev } = this.store.records();
    await this.storage!.write(this.path("all"), this.seal("all", records));
    await this.storage!.remove(this.path("new"));
    this.saved.base = { rev, at: Date.now() };
    delete this.saved.sent;
    this.save();
    await this.sweep(records);
  }
  /** Looked at once a day: without vault.json no further computer could join. */
  private async keepVault(): Promise<void> {
    const file = this.saved.vault?.file;
    if (!file || Date.now() - this.vaultSeen < DAY) return;
    if (!(await this.storage!.read("vault.json"))) await this.storage!.create("vault.json", Buffer.from(file, "base64"));
    this.vaultSeen = Date.now();
  }
  /** Attachments that no computer has any more. */
  private async sweep(records: SyncRecords): Promise<void> {
    const alive = new Set<string>();
    for (const data of Object.values(records.file ?? {})) {
      const meta = data.meta?.[0] as { task: string; sha256: string } | undefined;
      const task = meta && records.task?.[meta.task];
      if (meta && !(task?.gone?.[0] as { all?: boolean } | null | undefined)?.all) alive.add(this.vault!.fileName(meta.sha256));
    }
    for (const { name, modified } of await this.storage!.list("files")) {
      if (/^[0-9a-f]{40}$/.test(name) && !alive.has(name) && modified && Date.now() - modified > FORGET_FILE_MS) await this.storage!.remove(`files/${name}`);
    }
  }

  private path = (part: "all" | "new") => `devices/${this.saved.device.id}.${part}`;
  private seal(part: "all" | "new", records: SyncRecords, left = false): Buffer {
    const file: DeviceFile = { format: FORMAT, device: { id: this.saved.device.id, name: this.host }, at: new Date().toISOString(), ...(left ? { left: true } : {}), records };
    return this.vault!.seal(this.path(part), Buffer.from(JSON.stringify(file)));
  }
}

/** The vault that is there, or a new one when this is the first computer. */
async function unlock(storage: SyncStorage, passphrase: string): Promise<{ vault: Vault; file: Buffer }> {
  const found = await storage.read("vault.json");
  if (found) return { vault: Vault.open(found, passphrase), file: found };
  // Files without their vault: a cloud drive that is still downloading, not an empty place.
  if ((await storage.list("devices")).some((item) => OWN.test(item.name))) throw new SyncError("folder", "vault.json has not arrived yet");
  const made = Vault.create(passphrase);
  if (await storage.create("vault.json", made.file)) return made;
  const file = (await storage.read("vault.json")) ?? Buffer.alloc(0);
  return { vault: Vault.open(file, passphrase), file };
}

const refused = (error: unknown) => (error instanceof SyncError
  ? TodoCueError.validation(`Syncing could not be turned on: ${error.message}`, { reason: error.code }) : error);

function folderOf(input: string): string {
  const folder = path.resolve(input);
  if (!path.isAbsolute(input) || folder === path.parse(folder).root) throw TodoCueError.validation("Give the full path of a folder", { reason: "folder" });
  return folder;
}
function addressOf(input: string): string {
  const match = /^(https?):\/\/([A-Za-z0-9.-]+)(:\d{1,5})?(\/[^\s?#]*)?$/.exec(input);
  if (!match) throw TodoCueError.validation("Give the full address, starting with https://", { reason: "address" });
  if (match[1] === "http" && !isLocalHost(match[2]!.toLowerCase())) throw TodoCueError.validation("The address must start with https://", { reason: "address" });
  return input.replace(/\/+$/, "");
}

/** Cloud drives that keep a folder on this computer. */
function cloudFolders(): SyncSnapshot["suggestions"] {
  const home = os.homedir();
  const places: [string, string | undefined][] = [
    ["OneDrive", process.env.OneDriveConsumer ?? process.env.OneDrive], ["OneDrive", process.env.OneDriveCommercial], ["OneDrive", path.join(home, "OneDrive")],
    ["坚果云", path.join(home, "Nutstore Files")], ["坚果云", path.join(home, "Nutstore")], ["iCloud", path.join(home, "iCloudDrive")],
    ["iCloud", path.join(home, "Library", "Mobile Documents", "com~apple~CloudDocs")], ["Dropbox", path.join(home, "Dropbox")], ["Google Drive", path.join(home, "Google Drive")],
  ];
  const found = new Map<string, string>();
  for (const [name, folder] of places) if (folder && ![...found.values()].includes(folder) && fs.existsSync(folder)) found.set(folder, name);
  return [...found].map(([folder, name]) => ({ name, folder: path.join(folder, "TodoCue") }));
}
