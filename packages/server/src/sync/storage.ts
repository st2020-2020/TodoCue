import fs from "node:fs/promises";
import path from "node:path";
import { SyncError } from "./vault.js";

/** A place all the computers can reach. Paths are `vault.json`, `devices/<name>` and `files/<name>`. */
export interface SyncStorage {
  /** What is in one of the folders; `tag` changes whenever the content does. */
  list(folder: string): Promise<{ name: string; tag: string; modified: number }[]>;
  read(file: string): Promise<Buffer | null>;
  write(file: string, data: Buffer): Promise<void>;
  /** False when somebody else made it first. */
  create(file: string, data: Buffer): Promise<boolean>;
  remove(file: string): Promise<void>;
  /** Make the folders. Fails when the place itself cannot be used. */
  prepare(): Promise<void>;
}
export const FOLDERS = ["devices", "files"] as const;

// ---- a folder that something else keeps in sync ---------------------------------------------

const BUSY = new Set(["EBUSY", "EPERM", "EACCES"]);
const BUSY_TRIES = 4, BUSY_WAIT_MS = 250;

export class FolderStorage implements SyncStorage {
  constructor(private readonly root: string) {}

  private at = (file: string) => path.join(this.root, ...file.split("/"));
  private async doing<T>(work: () => Promise<T>): Promise<T> {
    for (let again = BUSY_TRIES; ; again--) try {
      return await work();
    } catch (error) {
      // The cloud drive has the file open for a moment, to send or to receive it.
      if (again > 0 && BUSY.has((error as NodeJS.ErrnoException).code ?? "")) {
        await new Promise((resolve) => setTimeout(resolve, BUSY_WAIT_MS));
        continue;
      }
      const code = (error as NodeJS.ErrnoException).code ?? "";
      if (code === "ENOSPC" || code === "EDQUOT") throw new SyncError("full", code);
      throw new SyncError("folder", code || (error as Error).message);
    }
  }
  async prepare() {
    await this.doing(async () => {
      // Its parent must exist: a cloud drive that is not running must not turn into a plain folder.
      await fs.access(path.dirname(this.root));
      for (const folder of FOLDERS) await fs.mkdir(this.at(folder), { recursive: true });
    });
  }
  async list(folder: string) {
    return this.doing(async () => {
      const found = [];
      for (const entry of await fs.readdir(this.at(folder), { withFileTypes: true })) {
        if (!entry.isFile()) continue;
        const { size, mtimeMs } = await fs.stat(path.join(this.at(folder), entry.name));
        found.push({ name: entry.name, tag: `${size}-${mtimeMs}`, modified: mtimeMs });
      }
      return found;
    });
  }
  async read(file: string) {
    return this.doing(async () => {
      try {
        return await fs.readFile(this.at(file));
      } catch (error) {
        if ((error as NodeJS.ErrnoException).code === "ENOENT") return null;
        throw error;
      }
    });
  }
  async write(file: string, data: Buffer) {
    await this.doing(async () => {
      // Whole or not at all, also for the program that copies the folder.
      const temporary = `${this.at(file)}.${process.pid}.tmp`;
      try {
        await fs.writeFile(temporary, data);
        await fs.rename(temporary, this.at(file));
      } catch (error) {
        await fs.rm(temporary, { force: true });
        throw error;
      }
    });
  }
  async create(file: string, data: Buffer) {
    return this.doing(async () => {
      try {
        await fs.writeFile(this.at(file), data, { flag: "wx" });
        return true;
      } catch (error) {
        if ((error as NodeJS.ErrnoException).code === "EEXIST") return false;
        throw error;
      }
    });
  }
  async remove(file: string) {
    await this.doing(() => fs.rm(this.at(file), { force: true }));
  }
}

// ---- WebDAV ---------------------------------------------------------------------------------

const TIMEOUT_MS = 30_000;
const PROPS = `<?xml version="1.0" encoding="utf-8"?><propfind xmlns="DAV:"><prop><getetag/><getlastmodified/><getcontentlength/><resourcetype/></prop></propfind>`;

export class WebDavStorage implements SyncStorage {
  private readonly root: string;
  private readonly authorization: string | null;
  constructor(url: string, user: string, password: string) {
    this.root = `${url.replace(/\/+$/, "")}/TodoCue`;
    this.authorization = user || password ? `Basic ${Buffer.from(`${user}:${password}`).toString("base64")}` : null;
  }

  private async send(method: string, file: string, options: { body?: Buffer | string; headers?: Record<string, string>; accept?: number[] } = {}): Promise<{ status: number; body: Buffer }> {
    let status: number, body: Buffer;
    try {
      const reply = await fetch(`${this.root}${file ? `/${file}` : ""}`, {
        method, body: options.body as never, redirect: "manual", signal: AbortSignal.timeout(TIMEOUT_MS),
        headers: { ...(this.authorization ? { Authorization: this.authorization } : {}), ...options.headers },
      });
      status = reply.status;
      body = Buffer.from(await reply.arrayBuffer());
    } catch (error) {
      const cause = (error as { cause?: { code?: unknown } }).cause?.code;
      throw new SyncError("offline", typeof cause === "string" ? cause : "no answer");
    }
    if ((status >= 200 && status < 300) || options.accept?.includes(status)) return { status, body };
    throw new SyncError(status === 401 || status === 403 ? "auth" : status === 404 || status === 409 ? "folder" : status === 413 || status === 507 ? "full" : "other", `HTTP ${status}`);
  }
  async prepare() {
    // 405: it is already there.
    for (const folder of ["", ...FOLDERS]) await this.send("MKCOL", folder && `${folder}/`, { accept: [405] });
  }
  async list(folder: string) {
    const { body } = await this.send("PROPFIND", `${folder}/`, { body: PROPS, headers: { Depth: "1", "Content-Type": "application/xml; charset=utf-8" } });
    return listing(body.toString("utf8"));
  }
  async read(file: string) {
    const { status, body } = await this.send("GET", file, { accept: [404] });
    return status === 404 ? null : body;
  }
  async write(file: string, data: Buffer) {
    await this.send("PUT", file, { body: data, headers: { "Content-Type": "application/octet-stream" } });
  }
  async create(file: string, data: Buffer) {
    const { status } = await this.send("PUT", file, { body: data, headers: { "Content-Type": "application/octet-stream", "If-None-Match": "*" }, accept: [412] });
    return status !== 412;
  }
  async remove(file: string) {
    await this.send("DELETE", file, { accept: [404] });
  }
}

const ENTITIES: Record<string, string> = { "&amp;": "&", "&lt;": "<", "&gt;": ">", "&quot;": "\"", "&apos;": "'" };
/** The files in a PROPFIND answer. Servers differ in their prefixes and in little else. */
export function listing(xml: string): { name: string; tag: string; modified: number }[] {
  const text = (part: string, name: string) => {
    const found = new RegExp(`<(?:[\\w.-]+:)?${name}(?:\\s[^>]*)?>([^<]*)<`, "i").exec(part)?.[1]?.trim() ?? "";
    return found.replace(/&(?:amp|lt|gt|quot|apos);/g, (entity) => ENTITIES[entity]!);
  };
  return xml.split(/<(?:[\w.-]+:)?response(?:\s[^>]*)?>/i).slice(1).flatMap((part) => {
    const href = text(part, "href");
    if (!href || href.endsWith("/") || /<(?:[\w.-]+:)?collection[\s/>]/i.test(part)) return [];
    const modified = text(part, "getlastmodified");
    return [{
      name: decodeURIComponent(href.slice(href.lastIndexOf("/") + 1)),
      tag: text(part, "getetag") || `${modified}-${text(part, "getcontentlength")}`,
      modified: Date.parse(modified) || 0,
    }];
  });
}
