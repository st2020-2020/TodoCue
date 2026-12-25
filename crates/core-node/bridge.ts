/**
 * Stands in for `packages/engine/src/index.ts` when the engine's own tests run against the Rust
 * core (`npm run test:rust`). Every decision is made in Rust; what is left here is what a host
 * does around it: timers, awaiting the notifier, and handing events on.
 */
import { createRequire } from "node:module";
import path from "node:path";
import { TodoCueError, type ErrorCode, type RuntimeEvent } from "@todocue/shared";
import { bindFocusEngine as bindReal } from "../../packages/engine/src/focus.js";
import type { NotificationSink } from "../../packages/engine/src/notifier.js";
import { systemClock, type Clock } from "../../packages/engine/src/time.js";
import { WallClockTimer } from "../../packages/engine/src/timer.js";

export * from "../../packages/engine/src/index.js";

interface Native {
  open(id: number, path: string | null, backups: string | null): string;
  close(id: number): void;
  attach(id: number, now: number, timezone: string | null, horizon: number | null): string;
  sql(id: number, text: string, params: string): string;
  exec(id: number, text: string): string;
  call(id: number, now: number, method: string, args: string): string;
  service(id: number, now: number, method: string, args: string): string;
}
const native = createRequire(import.meta.url)(path.join(import.meta.dirname, "../target/core.node")) as Native;

const revive = (_key: string, value: unknown) =>
  value && typeof value === "object" && "$blob" in value ? Buffer.from((value as { $blob: number[] }).$blob) : value;
function unwrap(text: string): { value: any; events?: RuntimeEvent[] } {
  const body = JSON.parse(text, revive);
  if (body.error?.sqlite) throw Object.assign(new Error(body.error.message), { code: body.error.sqlite });
  if (body.error) throw Object.assign(new TodoCueError(body.error.code as ErrorCode, body.error.message, body.error.details), { events: body.events });
  return body;
}

let nextId = 0;
export class RustDatabase {
  readonly id = ++nextId;
  open = true;
  readonly opened: { schemaVersion: number; appliedMigrations: number[]; backupPath: string | null };
  constructor(file: string, backups?: string) {
    this.opened = unwrap(native.open(this.id, file === ":memory:" ? null : file, backups ?? null)).value;
  }
  prepare(source: string) {
    let pluck = false;
    const rows = (params: unknown[]) => {
      const single = params[0];
      const named = params.length === 1 && single && typeof single === "object" && !Array.isArray(single);
      const { value } = unwrap(native.sql(this.id, source, JSON.stringify(named ? single : params.flat())));
      return { rows: ((value.rows ?? []) as Record<string, unknown>[]).map((row) => (pluck ? Object.values(row)[0] : row)), changes: value.changes as number };
    };
    const statement = {
      busy: false,
      pluck: () => { pluck = true; return statement; },
      all: (...params: unknown[]) => rows(params).rows,
      get: (...params: unknown[]) => rows(params).rows[0],
      run: (...params: unknown[]) => ({ changes: rows(params).changes, lastInsertRowid: 0 }),
      iterate: (...params: unknown[]) => rows(params).rows[Symbol.iterator](),
    };
    return statement;
  }
  exec(source: string) { unwrap(native.exec(this.id, source)); return this; }
  pragma(source: string, opts: { simple?: boolean } = {}) {
    const statement = this.prepare(`PRAGMA ${source}`);
    return opts.simple ? statement.pluck().get() : statement.all();
  }
  transaction<T>(fn: (...args: any[]) => T) {
    return (...args: unknown[]) => {
      this.exec("BEGIN");
      try { const result = fn(...args); this.exec("COMMIT"); return result; }
      catch (error) { this.exec("ROLLBACK"); throw error; }
    };
  }
  async backup(protection: number, job: number, engine: TaskEngine) { engine.call("protection.run", protection, job); }
  function() { /* planner_day lives in the core */ }
  close() { this.open = false; native.close(this.id); }
}

export const weekReview = (engine: TaskEngine, date?: string) => engine.call("review", date);

export function openDatabase(opts: { path: string; backupDir?: string; log?: (message: string) => void }) {
  const db = new RustDatabase(opts.path, opts.backupDir);
  for (const version of db.opened.appliedMigrations) opts.log?.(`applied migration v${version}`);
  return { db, path: opts.path, ...db.opened };
}

/** Sync records in Rust; carrying them is the server's part. */
export class SyncStore {
  constructor(private readonly engine: TaskEngine) {}
  exchange = (me: string, others: unknown[]) => this.engine.call("sync.exchange", me, others);
  records = (since = 0, by?: string) => this.engine.call("sync.records", since, by ?? null);
  rev = (): number => this.records(Number.MAX_SAFE_INTEGER).rev;
  reset() { this.engine.call("sync.reset"); }
  content = (id: string): Buffer | null => this.engine.call("sync.content", id);
  store = (id: string, content: Buffer) => this.engine.call("sync.store", id, [...content]);
}

/** Periodic rules in Rust; only awaiting the notifier stays here, as it will in the server. */
export class PeriodicStore {
  constructor(private readonly engine: TaskEngine) {}
  private on = (method: string, ...args: unknown[]) => this.engine.call(`periodic.${method}`, ...args);
  setReminderHome(home: string) { this.engine.call("setHome", home); }
  get = (id: string) => this.on("get", id);
  list = (query?: string) => this.on("list", query);
  history = (id: string) => this.on("history", id);
  occurrence = (id: string) => this.on("occurrence", id);
  preview = (input: unknown) => this.on("preview", input);
  create = (input: unknown) => this.on("create", input);
  update = (id: string, input: unknown) => this.on("update", id, input);
  action = (id: string, input: unknown) => this.on("action", id, input);
  away = (input: unknown) => this.on("away", input);
  claim = (id: string, input: unknown) => this.on("claim", id, input);
  receipt = (id: string, input: unknown) => this.on("receipt", id, input);
  nextWakeAtMs = (): number => this.on("wakeAt") ?? Infinity;
  async tick(notifier: NotificationSink, catchUp = false, wakeSince: number | null = null) {
    await this.deliverAll(notifier, this.on("tick", catchUp, wakeSince));
  }
  async deliverAll(notifier: NotificationSink, deliveries: unknown[]) {
    for (const delivery of deliveries) {
      const payload = this.on("notification", delivery);
      if (!payload) continue;
      let channel: string | null = null, error: string | null = null;
      try { channel = await notifier.deliver(payload); } catch (e) { error = (e as Error).message; }
      this.on("delivered", delivery, channel, error);
    }
  }
}

/** The scheduler's decisions in Rust; the timer and the awaiting stay here, as they will in the host. */
export class Scheduler {
  private readonly engine: TaskEngine;
  private readonly id: number;
  private readonly tickMs: number;
  private readonly opts: any;
  private readonly log: (message: string) => void;
  private timer: NodeJS.Timeout | null = null;
  private nextRunAt: number | null = null;
  private unsubscribe: (() => void) | null = null;
  private queued = false;
  private running = false;
  private ticking: Promise<void> | null = null;
  lastTickStartedAt: number | null = null;
  constructor(opts: any) {
    this.opts = opts;
    this.engine = opts.engine;
    this.log = opts.log ?? (() => {});
    this.tickMs = Math.max(1, Math.min(opts.tickMs ?? 5_000, Math.floor((opts.sleepGapMs ?? 30_000) / 2)));
    const { missedGraceMs, sleepGapMs, retryDelaysMs, giveUpAfterMs, requeueWindowMs } = opts;
    this.id = this.engine.call("scheduler.new", { missedGraceMs, sleepGapMs, giveUpAfterMs, requeueWindowMs, retryDelaysMs: retryDelaysMs?.length ? retryDelaysMs : undefined });
    if (opts.home) this.setReminderHome(opts.home);
  }
  private on(method: string, ...args: unknown[]) {
    try { return this.engine.call(`scheduler.${method}`, this.id, ...args); }
    finally { if (this.engine.db.open) for (const line of this.engine.call("scheduler.log", this.id)) this.log(line); }
  }
  private meeting = () => this.opts.meeting?.inMeeting(this.engine.now().getTime()) ?? false;
  get isTicking() { return this.ticking !== null; }
  get nextTickAt() { return this.nextRunAt; }
  setReminderHome(home: string) { this.engine.periodic.setReminderHome(home); if (this.running) this.reschedule(); }
  start() {
    if (this.running) return;
    this.running = true;
    this.on("start");
    this.unsubscribe = this.engine.onEvent(({ type }) => {
      if (!["reminder.updated", "periodic.created", "periodic.updated", "task.updated", "task.deleted"].includes(type) || this.ticking || this.queued) return;
      this.queued = true;
      queueMicrotask(() => { this.queued = false; this.reschedule(); });
    });
    void this.safeTick(true);
  }
  stop() { this.running = false; this.unsubscribe?.(); this.unsubscribe = null; this.clear(); }
  private clear() { if (this.timer) clearTimeout(this.timer); this.timer = null; this.nextRunAt = null; }
  private retry() {
    if (!this.running) return;
    this.nextRunAt = this.engine.now().getTime() + this.tickMs;
    this.timer = setTimeout(() => void this.safeTick(false), this.tickMs);
  }
  private reschedule() {
    if (!this.running || this.ticking) return;
    this.clear();
    try {
      this.nextRunAt = this.on("plan", this.meeting()) as number;
      this.arm(this.nextRunAt - this.engine.now().getTime());
    } catch (error) { this.log(`scheduler planning failed: ${error}`); this.retry(); }
  }
  private arm(remaining: number) {
    const delay = Math.max(1, Math.min(remaining, this.tickMs));
    this.timer = setTimeout(() => {
      if (!this.running || this.nextRunAt === null) return;
      const left = this.nextRunAt - this.engine.now().getTime();
      if (left <= 0 || this.on("jumped")) { void this.safeTick(false); return; }
      this.on("observe");
      if (delay === this.tickMs && left >= delay) this.timer?.refresh(); else this.arm(left);
    }, delay);
  }
  private async safeTick(catchUp: boolean) { try { await this.tick(catchUp); } catch (error) { this.log(`scheduler tick failed: ${error}`); } }
  async tick(catchUp = false): Promise<void> {
    if (this.ticking) return this.ticking;
    this.clear();
    this.ticking = this.pass(catchUp);
    try { await this.ticking; } catch (error) { this.retry(); throw error; } finally { this.ticking = null; }
    this.reschedule();
  }
  private async pass(catchUp: boolean) {
    this.lastTickStartedAt = this.engine.now().getTime();
    const { periodic, groups } = this.on("begin", catchUp);
    const send = async (payload: any) => { try { return [await this.opts.notifier.deliver(payload), null]; } catch (e) { return [null, (e as Error).message]; } };
    try {
      await Promise.all([this.engine.periodic.deliverAll(this.opts.notifier, periodic), (async () => {
        for (const group of groups) {
          const ready = this.on("prepare", group, this.meeting());
          if (ready) this.on("settle", ready.id, ...(await send(ready.payload)));
        }
      })()]);
    } finally { this.on("end"); }
  }
}

/** Backups in Rust. The copy itself runs between two calls, so a test can interfere as a user could. */
export class LocalProtection {
  private readonly id: number;
  private timer: InstanceType<typeof WallClockTimer>;
  private unsubscribe?: () => void;
  private operation: Promise<unknown> | null = null;
  private onFailure: (message: string) => void = () => {};
  constructor(private readonly engine: TaskEngine, private readonly delivering: () => boolean = () => false) {
    this.id = engine.call("protection.new");
    this.timer = new WallClockTimer(() => engine.now().getTime(), () => void this.automatic());
  }
  private on = (method: string, ...args: unknown[]) => this.engine.call(`protection.${method}`, this.id, ...args);
  status = () => this.on("status");
  private async copy(job: { id: number }): Promise<string | null> {
    await new Promise((resolve) => setImmediate(resolve));
    try { await this.engine.db.backup(this.id, job.id, this.engine); return null; } catch (error) { return (error as Error).message; }
  }
  private track<T>(work: Promise<T>) { this.operation = work.catch(() => {}); return work; }
  backup = async () => { const job = this.on("begin"); return this.track(this.copy(job).then((error) => this.on("finish", job.id, error))); };
  restore = async (id: string, revision: string) => {
    const job = this.on("restoreBegin", id, revision, this.delivering());
    return this.track(this.copy(job).then((error) => this.on("restoreFinish", job.id, error, this.delivering())));
  };
  start(onFailure: (message: string) => void) {
    if (this.unsubscribe) return;
    this.onFailure = onFailure;
    this.on("start");
    this.unsubscribe = this.engine.onEvent(({ type }) => { if (type !== "runtime.started" && type !== "day.changed") { this.on("changed"); this.arm(); } });
    this.arm();
  }
  private arm() { const next = this.on("nextAuto"); if (next !== null && next !== undefined && !this.timer.pending) this.timer.at(next); }
  private async automatic() {
    try { const job = this.on("autoBegin"); await this.track(this.copy(job).then((error) => this.on("autoFinish", job.id, error))); }
    catch { this.onFailure("Automatic backup deferred; retrying in one hour"); }
    if (this.unsubscribe) this.arm();
  }
  async stop() { this.unsubscribe?.(); this.unsubscribe = undefined; this.timer.cancel(); await this.operation; }
}

const homes = new Map<string, TaskEngine>();
export class FocusStore {
  constructor(private readonly engine: TaskEngine) {}
  private on = (method: string, ...args: unknown[]) => this.engine.call(`focus.${method}`, ...args);
  snapshot = () => this.on("snapshot");
  start = (input: unknown) => this.on("start", input);
  act = (action: string, input: unknown) => this.on("act", action, input);
  away = (seconds: number, sleeping?: unknown) => this.on("away", seconds, sleeping);
  reconcile = (deletedId?: string) => this.on("reconcile", deletedId);
  estimates = () => this.on("estimates");
  wakeAt = (alert = true): number => this.on("wakeAt", alert) ?? Infinity;
  claimAlert = () => this.on("claimAlert") ?? undefined;
  acknowledgeAlert = (id: string) => this.on("acknowledgeAlert", id);
}
export function bindFocusEngine(home: string, engine: TaskEngine) {
  homes.set(path.resolve(home), engine);
  const release = bindReal(home, engine as never);
  return () => { homes.delete(path.resolve(home)); release(); };
}
/** Without an engine of its own the TypeScript helper reads the file; here a second Rust connection does. */
export function getFocusState(home: string) {
  const bound = homes.get(path.resolve(home));
  if (bound?.db.open) return bound.call("focus.state");
  try {
    const { db } = openDatabase({ path: path.join(home, "todocue.sqlite") });
    try { return new TaskEngine({ db }).call("focus.state"); } finally { db.close(); }
  } catch { return null; }
}

const METHODS = [
  "context", "today", "getSetting", "setSetting", "createTask", "updateTask", "getTask", "getTaskDetail", "completeTask", "reopenTask",
  "cancelTask", "skipTask", "deleteTask", "snoozeTask", "listTrash", "purgeTask", "restoreTask", "purgeExpiredTrash", "listTasks",
  "ordering", "moveTask", "resetOrder", "undoOrder", "board", "todayView", "nextView", "getSeries", "listSeries", "getSeriesTasks",
  "createSeries", "stopSeries", "ensureSeriesInstances", "listReminders", "unhandledReminders", "dueReminders", "emitReminderCue",
  "markReminderSubmitted", "markReminderFailed", "requeueFailedReminders", "reminderDiagnostics", "agentReview", "setAgentReview",
  "acceptTask", "recordActivity", "listActivity", "pruneActivity", "idempotencyGet", "idempotencyPut", "pruneIdempotency", "maintain",
  "counts", "exportBundle", "projects", "emit",
] as const;

export class TaskEngine {
  readonly db: RustDatabase;
  readonly clock: Clock;
  readonly timezone: string;
  readonly horizonDays: number;
  readonly periodic: PeriodicStore;
  private readonly listeners = new Set<(event: RuntimeEvent) => void>();
  readonly attachments = {
    list: (task: string) => this.call("attachments.list", task),
    get: (task: string, id: string) => this.call("attachments.get", task, id),
  };

  constructor(opts: { db: RustDatabase; clock?: Clock; timezone?: string; horizonDays?: number }) {
    this.db = opts.db;
    this.clock = opts.clock ?? systemClock;
    this.horizonDays = opts.horizonDays ?? 30;
    this.timezone = unwrap(native.attach(this.db.id, this.clock.now().getTime(), opts.timezone ?? null, opts.horizonDays ?? null)).value;
    this.periodic = new PeriodicStore(this);
  }
  call(method: string, ...args: unknown[]): any {
    // Null stands for an argument left out: the core treats both as absent.
    const input = JSON.stringify(args.map((arg) => arg ?? null));
    const body = unwrap(native.call(this.db.id, this.clock.now().getTime(), method, input));
    this.announce(body.events);
    return body.value ?? (method.startsWith("list") ? [] : body.value);
  }
  service(method: string, args: object): any {
    const body = unwrap(native.service(this.db.id, this.clock.now().getTime(), method, JSON.stringify({ ...args, wall: Date.now() })));
    this.announce(body.events);
    return body.value;
  }
  private announce(events: RuntimeEvent[] = []) {
    for (const event of events) for (const listener of this.listeners) try { listener(event); } catch { /* as the engine does */ }
  }
  statement = (source: string) => this.db.prepare(source);
  now = () => this.clock.now();
  nowIso = () => this.clock.now().toISOString();
  onEvent(listener: (event: RuntimeEvent) => void) { this.listeners.add(listener); return () => this.listeners.delete(listener); }
  nextReminderAtMs = (): number => this.call("nextReminderAtMs") ?? Infinity;
  tasksById = (ids: string[]) => new Map(Object.entries(this.call("tasksById", ids)));
  tx<T>(fn: () => T): T {
    this.call("txBegin");
    let result: T;
    try { result = fn(); } catch (error) { this.call("txEnd", false); throw error; }
    this.call("txEnd", true);
    return result;
  }
}
for (const method of METHODS) (TaskEngine.prototype as any)[method] = function (this: TaskEngine, ...args: unknown[]) { return this.call(method, ...args); };
