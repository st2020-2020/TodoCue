import { isDeepStrictEqual } from "node:util";
import { ChecklistItem, MAX_ATTACHMENT_BYTES, OrderedGroup, Series, Task, WorkflowContext } from "@todocue/shared";
import { parseChecklistRow } from "./checklists.js";
import { TRASH_RETENTION_MS, type TaskEngine } from "./engine.js";
import { newReminderId } from "./ids.js";
import { seriesFromRow, taskFromRow, taskToRow, type SeriesRow, type TaskRow } from "./rows.js";
import { assertTimezone, toUtcIso } from "./time.js";

/**
 * Keeping several computers the same, without a server and without knowing who is online.
 *
 * Every synced item (task, series, attachment, list order, template) is a record of fields, and every
 * field remembers when it was changed and by which computer. Two copies of a record merge field by
 * field, the later change winning, so merging in any order, any number of times, gives the same
 * result everywhere. Nothing else in the engine knows about this: a change is noticed by comparing a
 * row with what the record last said (`absorb`), and a merged record is written back through the same
 * paths the app uses (`apply`). `docs/design/sync.md` has the reasons; crates/todocue-core/src/sync.rs
 * does the same thing.
 */

/** The value, when it was changed (ms), and the computer it was changed on. */
export type SyncField = [value: unknown, at: number, by: string];
export type SyncData = Record<string, SyncField>;
/** By kind (`task`, `series`, `file`, `list`), then by id. */
export type SyncRecords = Record<string, Record<string, SyncData>>;
type Fields = Record<string, unknown>;

export interface SyncFile {
  id: string;
  sha256: string;
}
export interface SyncResult {
  /** Records that changed, here or by merging. */
  changed: number;
  /** Attachments other computers have and this one does not. */
  wanted: SyncFile[];
  /** Attachments whose content is here. */
  held: SyncFile[];
}

/** In the Trash since `at`; with `all`, deleted for good. */
interface Gone {
  at: string;
  all?: true;
}
interface Stored {
  data: SyncData;
  /** What the row said last time: `=` the same as the record, `-` there is none on purpose, `!` deleted for good by hand, null not yet written. */
  local: string | null;
}

/** These only move forward, whoever writes later: the last reminder shown, the last day generated. */
const FORWARD = new Set(["told", "through"]);
/** Put-offs remembered per task. */
const MAX_LOG = 50;

function newer(name: string, a: SyncField, b: SyncField): SyncField {
  if (FORWARD.has(name) && a[0] !== b[0]) return String(a[0] ?? "") > String(b[0] ?? "") ? a : b;
  if (a[1] !== b[1]) return a[1] > b[1] ? a : b;
  return a[2] >= b[2] ? a : b;
}
export function mergeSyncData(a: SyncData, b: SyncData): SyncData {
  const merged: SyncData = { ...a };
  for (const [name, field] of Object.entries(b)) merged[name] = merged[name] ? newer(name, merged[name], field) : field;
  return tidy(merged);
}
const goneOf = (data: SyncData) => (data.gone?.[0] ?? null) as Gone | null;
/** What was deleted for good leaves nothing but the fact. */
const tidy = (data: SyncData): SyncData => (goneOf(data)?.all ? { gone: data.gone! } : data);
const valuesOf = (data: SyncData): Fields => Object.fromEntries(Object.entries(data).map(([name, [value]]) => [name, value]));
const same = (a: unknown, b: unknown) => isDeepStrictEqual(a ?? null, b ?? null);
const sameFields = (a: Fields, b: Fields) => [...new Set([...Object.keys(a), ...Object.keys(b)])]
  .every((name) => FORWARD.has(name) || same(a[name], b[name]));
const present = (fields: Fields) => Object.fromEntries(Object.entries(fields).filter(([, value]) => value !== null));

const TEMPLATES_KEY = "checklists.templates";

export class SyncStore {
  private next = 0;
  /** Records touched in this exchange, still to be saved. */
  private touched = new Map<string, Stored>();
  private stored = new Map<string, Stored>();

  constructor(private readonly engine: TaskEngine) {}

  /** Note what changed here, merge what the others say, and bring the database in line. */
  exchange(me: string, others: SyncRecords[]): SyncResult {
    return this.engine.tx(() => {
      const now = this.engine.now().getTime();
      this.load();
      this.absorb(me, now);
      for (const records of others) this.merge(records);
      this.apply(me, now);
      return { changed: this.save(), ...this.files() };
    });
  }

  /** Records changed after `since`; with `by`, only those that computer had a hand in. */
  records(since = 0, by?: string): { records: SyncRecords; rev: number; count: number } {
    const records: SyncRecords = {};
    let count = 0;
    const rows = this.engine.statement("SELECT kind, id, data FROM sync_records WHERE rev > ? ORDER BY kind, id").all(since) as { kind: string; id: string; data: string }[];
    for (const { kind, id, data } of rows) {
      const parsed = JSON.parse(data) as SyncData;
      if (by !== undefined && !Object.values(parsed).some((field) => field[2] === by)) continue;
      (records[kind] ??= {})[id] = parsed;
      count++;
    }
    return { records, count, rev: this.rev() };
  }

  /** The latest revision; 0 in a database that has never synced. */
  rev(): number {
    return this.engine.statement("SELECT coalesce(max(rev), 0) FROM sync_records").pluck().get() as number;
  }

  /** Forget everything about syncing; the tasks stay. */
  reset(): void {
    this.engine.statement("DELETE FROM sync_records").run();
  }

  content(id: string): Buffer | null {
    for (const table of ["attachments", "trash_attachments"]) {
      const found = this.engine.statement(`SELECT content FROM ${table} WHERE id = ?`).pluck().get(id) as Buffer | undefined;
      if (found) return found;
    }
    return null;
  }

  /** An attachment that has arrived. False when it is no longer wanted. */
  store(id: string, content: Buffer): boolean {
    return this.engine.tx(() => {
      const row = this.engine.statement("SELECT data, local FROM sync_records WHERE kind = 'file' AND id = ?").get(id) as { data: string; local: string | null } | undefined;
      const data = row && (JSON.parse(row.data) as SyncData);
      const meta = data && !goneOf(data) ? (data.meta?.[0] as FileMeta | undefined) : undefined;
      if (!meta || content.length !== meta.size || content.length > MAX_ATTACHMENT_BYTES || this.content(id)) return false;
      const task = this.place(meta.task);
      if (!task) return false;
      this.engine.statement(`INSERT INTO ${task === "live" ? "" : "trash_"}attachments (id, task_id, name, media_type, size, sha256, content, created_at)
        VALUES (?, ?, ?, ?, ?, ?, ?, ?)`).run(id, meta.task, meta.name, meta.type, meta.size, meta.sha256, content, meta.at);
      this.engine.statement("UPDATE sync_records SET local = '=' WHERE kind = 'file' AND id = ?").run(id);
      if (task === "live") this.engine.emit("task.updated", meta.task);
      return true;
    });
  }

  // ---- noticing ------------------------------------------------------------------------------

  private load(): void {
    this.touched.clear();
    this.stored.clear();
    this.next = this.rev() + 1;
    const rows = this.engine.statement("SELECT kind, id, data, local FROM sync_records").all() as { kind: string; id: string; data: string; local: string | null }[];
    for (const { kind, id, data, local } of rows) this.stored.set(`${kind}:${id}`, { data: JSON.parse(data) as SyncData, local });
  }
  private get(key: string): Stored | undefined {
    return this.touched.get(key) ?? this.stored.get(key);
  }

  /** What was changed on this computer since the last time gets this computer's stamp. */
  private absorb(me: string, now: number): void {
    const seen = new Set<string>();
    for (const [key, { fields, at }] of this.project()) {
      seen.add(key);
      const record = this.stored.get(key);
      const base = !record || record.local === null || record.local === "-" ? {} : record.local === "=" ? valuesOf(record.data) : JSON.parse(record.local) as Fields;
      const data: SyncData = { ...record?.data };
      let changed = !record;
      for (const name of new Set([...Object.keys(fields), ...Object.keys(base)])) {
        const value = fields[name] ?? null, before = data[name];
        if (FORWARD.has(name)) {
          if (String(value ?? "") <= String(before?.[0] ?? "")) continue;
        } else if (record && same(value, base[name])) continue;
        data[name] = [value, record ? Math.max(now, (before?.[1] ?? 0) + 1) : at, me];
        changed = true;
      }
      if (changed) this.touched.set(key, { data, local: "=" });
    }
    for (const [key, record] of this.stored) if (!seen.has(key)) this.missing(key, record, me, now);
  }

  /** A record without a row: deleted for good, cleared out by time, or taken away by restoring a backup. */
  private missing(key: string, { data, local }: Stored, me: string, now: number): void {
    const gone = goneOf(data);
    if (gone?.all || local === null) return;
    const had = local !== "-";
    if (key.startsWith("task:")) {
      if (gone && Date.parse(gone.at) + TRASH_RETENTION_MS <= now) {
        // The same on every computer, and just after the deletion: a restore on another one still wins.
        const [, at, by] = data.gone!;
        this.touched.set(key, { data: tidy({ ...data, gone: [{ at: gone.at, all: true }, at + 1, by] }), local: "-" });
      } else if (had) {
        const at = toUtcIso(new Date(now));
        const next: SyncData = { ...data, gone: [gone || local === "!" ? { at: gone?.at ?? at, all: true } : { at }, Math.max(now, (data.gone?.[1] ?? 0) + 1), me] };
        this.touched.set(key, { data: tidy(next), local: "-" });
      }
    } else if (key.startsWith("file:") && had) {
      // Taken off a task that is still here. When the task itself went, the task's record says so.
      const taken = this.place((data.meta?.[0] as FileMeta | undefined)?.task ?? "");
      this.touched.set(key, taken
        ? { data: { gone: [{ at: toUtcIso(new Date(now)), all: true }, Math.max(now, (data.gone?.[1] ?? 0) + 1), me] }, local: "-" }
        : { data, local: "-" });
    }
  }

  private place(id: string): "live" | "trash" | null {
    if (this.engine.statement("SELECT 1 FROM tasks WHERE id = ?").get(id)) return "live";
    return this.engine.statement("SELECT 1 FROM trash_tasks WHERE id = ?").get(id) ? "trash" : null;
  }

  /** Every row as the fields of its record; with `only`, just these tasks. */
  private project(only?: string[]): Map<string, { fields: Fields; at: number }> {
    const { engine } = this;
    const pick = only ? JSON.stringify(only) : null;
    const all = <T>(sql: string) => engine.statement(sql).all(pick, pick) as T[];
    const within = (column: string) => `(? IS NULL OR ${column} IN (SELECT value FROM json_each(?)))`;
    const out = new Map<string, { fields: Fields; at: number }>();
    for (const prefix of ["", "trash_"]) {
      const map = <T extends { task_id: string }>(sql: string) => new Map(all<T>(sql).map((row) => [row.task_id, row]));
      const origins = map<{ task_id: string; origin: string; created_at: string; pending: number }>(`SELECT * FROM ${prefix}task_origins WHERE ${within("task_id")}`);
      const steps = map<{ task_id: string; items: string; subtask_ids: string }>(`SELECT * FROM ${prefix}task_checklists WHERE ${within("task_id")}`);
      const contexts = map<{ task_id: string; context: string }>(`SELECT task_id, context FROM ${prefix ? "trash_workflows" : "task_workflows"} WHERE ${within("task_id")}`);
      const counts = map<{ task_id: string; planner_deferrals: number }>(`SELECT task_id, planner_deferrals FROM ${prefix}task_stats WHERE planner_deferrals > 0 AND ${within("task_id")}`);
      const told = map<{ task_id: string; at: string }>(`SELECT task_id, max(fire_at) AS at FROM ${prefix}reminders WHERE status IN ('submitted', 'missed') AND ${within("task_id")} GROUP BY task_id`);
      const logs = new Map<string, [string, string, string][]>();
      for (const row of all<{ task_id: string; at: string; from_day: string; to_day: string }>(`SELECT * FROM ${prefix}task_deferrals WHERE ${within("task_id")} ORDER BY rowid`)) {
        logs.set(row.task_id, [...(logs.get(row.task_id) ?? []), [row.at, row.from_day, row.to_day] as [string, string, string]].slice(-MAX_LOG));
      }
      for (const row of all<TaskRow & { deleted_at?: string }>(`SELECT * FROM ${prefix}tasks WHERE ${within("id")}`)) {
        const task = taskFromRow(row);
        const origin = origins.get(row.id), list = steps.get(row.id), context = contexts.get(row.id), count = counts.get(row.id);
        const parsed = context && (JSON.parse(context.context) as object);
        const items = list && (JSON.parse(list.items) as unknown[]), subtasks = list && (JSON.parse(list.subtask_ids) as unknown[]);
        const fields: Fields = {
          made: task.createdAt, title: task.title, notes: task.notes, project: task.project, priority: task.priority, estimate: task.estimateMinutes,
          plan: [task.scheduledDate, task.scheduledAt, task.timezone], due: [task.dueDate, task.dueAt], remind: task.reminderAt,
          status: [task.status, task.completedAt], series: task.seriesId ? [task.seriesId, task.occurrenceDate] : null,
          ...present({
            origin: origin ? [origin.origin, origin.created_at, origin.pending === 1] : null,
            steps: items?.length || subtasks?.length ? [items, subtasks] : null,
            context: parsed && Object.keys(parsed).length ? parsed : null,
            later: count ? [count.planner_deferrals, logs.get(row.id) ?? []] : null,
            told: told.get(row.id)?.at ?? null,
            gone: row.deleted_at ? { at: row.deleted_at } satisfies Gone : null,
          }),
        };
        // An instance nobody has touched says nothing new: the others make the same one themselves,
        // perhaps after this one was already done elsewhere.
        const untouched = task.seriesId !== null && task.version === 1 && task.status === "todo";
        out.set(`task:${row.id}`, { fields, at: untouched ? 0 : Date.parse(task.updatedAt) });
      }
    }
    if (only) return out;
    for (const row of engine.statement("SELECT * FROM series").all() as SeriesRow[]) {
      const { title, notes, project, priority, estimateMinutes, rule, scheduledTime, reminderTime, timezone, startDate, endDate, ...rest } = seriesFromRow(row);
      out.set(`series:${row.id}`, {
        at: Date.parse(rest.updatedAt),
        fields: { made: rest.createdAt, body: { title, notes, project, priority, estimateMinutes, rule, scheduledTime, reminderTime, timezone, startDate, endDate },
          status: [rest.status, rest.stoppedAt], ...present({ through: rest.generatedThrough }) },
      });
    }
    for (const prefix of ["", "trash_"]) {
      for (const row of engine.statement(`SELECT id, task_id, name, media_type, size, sha256, created_at FROM ${prefix}attachments`).all() as FileRow[]) {
        out.set(`file:${row.id}`, { at: Date.parse(row.created_at), fields: { meta: { task: row.task_id, name: row.name, type: row.media_type, size: row.size, sha256: row.sha256, at: row.created_at } satisfies FileMeta } });
      }
    }
    const { groups } = engine.ordering();
    if (groups.length || this.stored.has("list:order")) out.set("list:order", { at: 0, fields: { value: groups } });
    const templates = this.templates().templates;
    if (templates.length || this.stored.has("list:templates")) out.set("list:templates", { at: 0, fields: { value: templates } });
    return out;
  }
  private templates(): { version: number; templates: unknown[] } {
    const raw = this.engine.getSetting(TEMPLATES_KEY);
    return raw ? JSON.parse(raw) as { version: number; templates: unknown[] } : { version: 0, templates: [] };
  }

  // ---- merging and writing back ----------------------------------------------------------------

  private merge(records: SyncRecords): void {
    for (const [kind, entries] of Object.entries(records)) for (const [id, theirs] of Object.entries(entries)) {
      const key = `${kind}:${id}`;
      const mine = this.get(key);
      const data = mine ? mergeSyncData(mine.data, theirs) : tidy(theirs);
      if (!mine || !isDeepStrictEqual(data, mine.data)) this.touched.set(key, { data, local: mine?.local ?? null });
    }
  }

  private apply(me: string, now: number): void {
    // Whatever could not be written last time is tried again: what it needs may have arrived.
    for (const [key, record] of this.stored) if (record.local === null && !this.touched.has(key)) this.touched.set(key, record);
    const keys = (kind: string) => [...this.touched.keys()].filter((key) => key.startsWith(`${kind}:`));
    const stopped = keys("series").filter((key) => this.applySeries(key));
    const tasks = keys("task");
    for (const key of tasks) this.applyTask(key.slice(5), me, now);
    for (const key of stopped) this.cancelLeft(key.slice(7));
    for (const key of keys("file")) this.applyFile(key);
    for (const key of keys("list")) this.applyList(key);
    // Compare the rows as they came out, so that nothing written here looks like a change next time.
    const rows = this.project([...this.touched.keys()].filter((key) => key.startsWith("task:")).map((key) => key.slice(5)));
    for (const [key, { fields }] of rows) {
      const record = this.touched.get(key)!;
      record.local = sameFields(fields, valuesOf(record.data)) ? "=" : JSON.stringify(fields);
    }
  }

  /** True when this is what stopped it. */
  private applySeries(key: string): boolean {
    const record = this.touched.get(key)!, id = key.slice(7);
    const at = <T>(name: string) => (record.data[name]?.[0] ?? null) as T;
    const row = this.engine.statement("SELECT * FROM series WHERE id = ?").get(id) as SeriesRow | undefined;
    const current = row && seriesFromRow(row);
    const [status, stoppedAt] = at<[string, string | null] | null>("status") ?? ["active", null];
    const body = at<Fields | null>("body");
    const parsed = body && Series.safeParse({ ...body, id, status, stoppedAt, generatedThrough: at("through"),
      version: (current?.version ?? 0) + 1, createdAt: at("made"), updatedAt: this.engine.nowIso() });
    if (!parsed || !parsed.success) return false;
    record.local = "=";
    const series = parsed.data;
    if (current && isDeepStrictEqual({ ...current, version: 0, updatedAt: "" }, { ...series, version: 0, updatedAt: "" })) return false;
    this.engine.writeSeries(series, !current);
    this.engine.queueEvent({ type: current ? "series.updated" : "series.created", id });
    return series.status === "stopped" && current?.status !== "stopped";
  }
  /** Stopping cancelled the instances the other computer knew; the ones only made here are left. */
  private cancelLeft(series: string): void {
    const rows = this.engine.statement("SELECT * FROM tasks WHERE series_id = ? AND status = 'todo' AND version = 1 AND occurrence_date > ?")
      .all(series, this.engine.today()) as TaskRow[];
    for (const { id } of rows) if (!this.touched.has(`task:${id}`)) this.engine.cancelTask(id);
  }

  private applyTask(id: string, me: string, now: number): void {
    const { engine } = this;
    const record = this.touched.get(`task:${id}`)!;
    const gone = goneOf(record.data);
    let place = this.place(id);
    if (gone) record.local = "-";
    if (gone?.all) {
      if (place === "live") engine.deleteTask(id);
      if (place) engine.purgeDeleted(id);
      return;
    }
    // Deleted before this computer ever saw it: it can still be brought back from here.
    if (gone && !place && Date.parse(gone.at) + TRASH_RETENTION_MS <= now) return;
    const task = this.taskOf(id, record.data);
    if (!task || (task.seriesId && !engine.statement("SELECT 1 FROM series WHERE id = ?").get(task.seriesId))) return;
    if (task.seriesId) {
      const twin = engine.statement("SELECT id FROM tasks WHERE series_id = ? AND occurrence_date = ? AND id <> ?").pluck()
        .get(task.seriesId, task.occurrenceDate, id) as string | undefined;
      if (twin && !gone) return this.unite(id, twin, me, now);
      if (twin) return;
    }
    // On its way to the Trash, or there already: written only when something else changed as well.
    const plain = (fields: Fields) => ({ ...fields, gone: null });
    const settled = gone && place && sameFields(plain(this.project([id]).get(`task:${id}`)!.fields), plain(valuesOf(record.data)));
    if (!settled) {
      this.writeTask(task, record.data, place);
      place = "live";
    }
    if (gone) {
      if (place !== "trash") engine.deleteTask(id);
      engine.statement("UPDATE trash_tasks SET deleted_at = ? WHERE id = ?").run(gone.at, id);
    } else record.local = "=";
  }

  private writeTask(task: Task, data: SyncData, place: "live" | "trash" | null): void {
    const { engine } = this, { id } = task;
    if (place === "trash") {
      const { version } = engine.statement("SELECT version FROM trash_tasks WHERE id = ?").get(id) as { version: number };
      engine.restoreTask(id, version);
      place = "live";
    }
    const row = place && (engine.statement("SELECT * FROM tasks WHERE id = ?").get(id) as TaskRow);
    const before = row && taskFromRow(row);
    task.updatedAt = engine.nowIso();
    if (!before) {
      engine.insertTask(task);
      engine.queueEvent({ type: "task.created", id, ...(task.seriesId ? { related: { seriesId: task.seriesId } } : {}) });
    } else {
      task.version = before.version + 1;
      const plain = (value: Task) => ({ ...taskToRow(value), version: 0, updated_at: "" });
      if (isDeepStrictEqual(plain(task), plain(before))) task.version = before.version;
      else engine.writeTask(task);
      engine.queueEvent({ type: "task.updated", id });
    }
    this.applyExtras(task, data);
    this.applyTold(task, (data.told?.[0] ?? null) as string | null);
    engine.syncReminder(task);
  }

  /** Two computers made the same instance under different ids (before ids were derived). One id stays, with both sides' changes. */
  private unite(id: string, twin: string, me: string, now: number): void {
    const [winner, loser] = id < twin ? [id, twin] : [twin, id];
    const merged = mergeSyncData(this.get(`task:${id}`)!.data, this.get(`task:${twin}`)?.data ?? {});
    const end: SyncField = [{ at: toUtcIso(new Date(now)), all: true }, now, me];
    this.touched.set(`task:${loser}`, { data: { gone: end }, local: "-" });
    this.touched.set(`task:${winner}`, { data: merged, local: null });
    if (this.place(loser)) {
      this.engine.deleteTask(loser);
      this.engine.purgeDeleted(loser);
    }
    this.applyTask(winner, me, now);
  }

  private taskOf(id: string, data: SyncData): Task | null {
    const at = <T>(name: string) => (data[name]?.[0] ?? null) as T;
    const [scheduledDate, scheduledAt, timezone] = at<[string | null, string | null, string] | null>("plan") ?? [null, null, this.engine.timezone];
    const [dueDate, dueAt] = at<[string | null, string | null] | null>("due") ?? [null, null];
    const [status, completedAt] = at<[string, string | null] | null>("status") ?? ["todo", null];
    const [seriesId, occurrenceDate] = at<[string, string] | null>("series") ?? [null, null];
    const parsed = Task.safeParse({
      attachments: [], id, title: at("title"), notes: at("notes"), project: at("project"), priority: at("priority") ?? "none", estimateMinutes: at("estimate"),
      scheduledDate, scheduledAt, dueDate, dueAt, reminderAt: at("remind"), timezone, status, completedAt, seriesId, occurrenceDate,
      version: 1, createdAt: at("made"), updatedAt: at("made"),
    });
    try {
      return parsed.success && assertTimezone(parsed.data.timezone) ? parsed.data : null;
    } catch {
      return null;
    }
  }

  private applyExtras(task: Task, data: SyncData): void {
    const { id } = task;
    const run = (sql: string, ...values: unknown[]) => this.engine.statement(sql).run(...values);
    const value = <T>(name: string) => (data[name]?.[0] ?? null) as T | null;
    const origin = value<[string, string, boolean]>("origin");
    if (origin) run("INSERT OR REPLACE INTO task_origins (task_id, origin, created_at, pending) VALUES (?, ?, ?, ?)", id, origin[0], origin[1], origin[2] ? 1 : 0);
    const [items, subtasks] = value<[unknown, unknown]>("steps") ?? [[], []];
    const list = ChecklistItem.array().safeParse(items);
    const row = { task_id: id, items: JSON.stringify(list.success ? list.data : []), subtask_ids: JSON.stringify(subtasks ?? []) };
    const before = this.engine.statement("SELECT version, items, subtask_ids FROM task_checklists WHERE task_id = ?").get(id) as { version: number; items: string; subtask_ids: string } | undefined;
    if (before ? before.items !== row.items || before.subtask_ids !== row.subtask_ids : row.items !== "[]" || row.subtask_ids !== "[]") {
      const version = (before?.version ?? 0) + 1;
      if (sound({ ...row, version }, id)) run(`INSERT INTO task_checklists (task_id, version, items, subtask_ids) VALUES (?, ?, ?, ?)
        ON CONFLICT(task_id) DO UPDATE SET version = excluded.version, items = excluded.items, subtask_ids = excluded.subtask_ids`, id, version, row.items, row.subtask_ids);
    }
    const context = WorkflowContext.safeParse(value("context") ?? {});
    const kept = this.engine.statement("SELECT version, context FROM task_workflows WHERE task_id = ?").get(id) as { version: number; context: string } | undefined;
    if (context.success && !isDeepStrictEqual(context.data, kept ? JSON.parse(kept.context) : {})) {
      run(`INSERT INTO task_workflows (task_id, version, context, wait_data) VALUES (?, ?, ?, NULL)
        ON CONFLICT(task_id) DO UPDATE SET version = excluded.version, context = excluded.context`, id, (kept?.version ?? 0) + 1, JSON.stringify(context.data));
    }
    // Writing the new day above counted a put-off of its own; the record knows how many there were.
    const [count, log] = value<[number, [string, string, string][]]>("later") ?? [0, []];
    if (count) run("INSERT INTO task_stats (task_id, planner_deferrals) VALUES (?, ?) ON CONFLICT(task_id) DO UPDATE SET planner_deferrals = excluded.planner_deferrals", id, count);
    else run("UPDATE task_stats SET planner_deferrals = 0 WHERE task_id = ?", id);
    run("DELETE FROM task_deferrals WHERE task_id = ?", id);
    for (const [at, from, to] of log) run("INSERT INTO task_deferrals (task_id, at, from_day, to_day) VALUES (?, ?, ?, ?)", id, at, from, to);
  }

  /** A reminder already shown on another computer is not shown again on this one. */
  private applyTold(task: Task, told: string | null): void {
    if (!told) return;
    const now = this.engine.nowIso();
    const settled = this.engine.statement("UPDATE reminders SET status = 'submitted', submitted_at = ?, channel = 'sync', updated_at = ? WHERE task_id = ? AND status = 'pending' AND fire_at <= ?")
      .run(now, now, task.id, told).changes;
    const at = task.reminderAt;
    const missing = at && at <= told && !this.engine.statement("SELECT 1 FROM reminders WHERE task_id = ? AND fire_at = ? AND status IN ('submitted', 'missed', 'failed')").get(task.id, at);
    if (missing) {
      this.engine.statement(`INSERT INTO reminders (id, task_id, fire_at, status, attempts, last_error, submitted_at, channel, next_attempt_at, created_at, updated_at)
        VALUES (?, ?, ?, 'submitted', 0, NULL, ?, 'sync', NULL, ?, ?)`).run(newReminderId(), task.id, at, now, now, now);
    }
    if (settled || missing) this.engine.queueEvent({ type: "reminder.updated", id: null, related: { taskId: task.id } });
  }

  private applyFile(key: string): void {
    const record = this.touched.get(key)!, id = key.slice(5);
    const here = this.content(id) !== null;
    if (!goneOf(record.data)) {
      if (here) record.local = "=";
      return;
    }
    if (here) {
      const owner = this.engine.statement("SELECT task_id FROM attachments WHERE id = ?").pluck().get(id) as string | undefined;
      this.engine.statement("DELETE FROM attachments WHERE id = ?").run(id);
      this.engine.statement("DELETE FROM trash_attachments WHERE id = ?").run(id);
      if (owner) this.engine.queueEvent({ type: "task.updated", id: owner });
    }
    record.local = "-";
  }

  private applyList(key: string): void {
    const record = this.touched.get(key)!;
    const value = record.data.value?.[0];
    if (key === "list:order") {
      const groups = OrderedGroup.array().safeParse(value);
      if (!groups.success) return;
      if (!isDeepStrictEqual(groups.data, this.engine.ordering().groups)) {
        this.engine.statement("UPDATE list_ordering SET groups = ?, revision = revision + 1, undo = NULL WHERE singleton = 1").run(JSON.stringify(groups.data));
        this.engine.queueEvent({ type: "task.updated", id: null });
      }
    } else if (key === "list:templates" && Array.isArray(value)) {
      const { version, templates } = this.templates();
      if (!isDeepStrictEqual(value, templates)) {
        this.engine.setSetting(TEMPLATES_KEY, JSON.stringify({ version: version + 1, templates: value }));
        this.engine.queueEvent({ type: "task.updated", id: null, related: { checklistTemplatesVersion: String(version + 1) } });
      }
    } else return;
    record.local = "=";
  }

  private save(): number {
    const write = this.engine.statement(`INSERT INTO sync_records (kind, id, data, local, rev) VALUES (?, ?, ?, ?, ?)
      ON CONFLICT(kind, id) DO UPDATE SET data = excluded.data, local = excluded.local, rev = excluded.rev`);
    const mark = this.engine.statement("UPDATE sync_records SET local = ? WHERE kind = ? AND id = ?");
    let changed = 0;
    for (const [key, record] of this.touched) {
      const cut = key.indexOf(":"), kind = key.slice(0, cut), id = key.slice(cut + 1);
      const before = this.stored.get(key);
      if (before && isDeepStrictEqual(before.data, record.data)) {
        if (before.local !== record.local) mark.run(record.local, kind, id);
        continue;
      }
      write.run(kind, id, JSON.stringify(record.data), record.local, this.next);
      changed++;
    }
    this.touched.clear();
    this.stored.clear();
    return changed;
  }

  private files(): Pick<SyncResult, "wanted" | "held"> {
    const wanted: SyncFile[] = [], held: SyncFile[] = [];
    for (const { id, data } of this.engine.statement("SELECT id, data FROM sync_records WHERE kind = 'file'").all() as { id: string; data: string }[]) {
      const record = JSON.parse(data) as SyncData;
      const meta = record.meta?.[0] as FileMeta | undefined;
      if (goneOf(record) || !meta) continue;
      if (this.engine.statement("SELECT 1 FROM attachments WHERE id = ? UNION ALL SELECT 1 FROM trash_attachments WHERE id = ?").get(id, id)) held.push({ id, sha256: meta.sha256 });
      else if (this.place(meta.task)) wanted.push({ id, sha256: meta.sha256 });
    }
    return { wanted, held };
  }
}

function sound(row: Parameters<typeof parseChecklistRow>[0], id: string): boolean {
  try {
    return !!parseChecklistRow(row, id);
  } catch {
    return false;
  }
}

interface FileRow {
  id: string; task_id: string; name: string; media_type: string; size: number; sha256: string; created_at: string;
}
interface FileMeta {
  task: string; name: string; type: string; size: number; sha256: string; at: string;
}
