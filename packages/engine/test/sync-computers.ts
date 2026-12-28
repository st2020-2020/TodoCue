import type { SyncRecords, SyncResult, SyncStore } from "../src/index.js";
import type { makeEngine } from "./helpers.js";

/** Computers that sync, for sync.test.ts and for crates/core-node/sync-mixed.test.ts. */
export const START = "2027-01-13T02:00:00Z"; // a Wednesday, ten in the morning in Shanghai
export const MINUTE = 60_000, DAY = 86_400_000;
export const file = (text: string, name = "a.txt") => ({ name, dataBase64: Buffer.from(text).toString("base64") });

type World = Pick<ReturnType<typeof makeEngine>, "clock" | "engine">;
export interface Computer extends World {
  name: string;
  sync: SyncStore;
  /** Take in what these others have published, and say what changed. */
  hear: (...others: Computer[]) => SyncResult;
  /** Everything this one would publish. */
  says: () => SyncRecords;
}
/** `Store` is the class that belongs to this engine: the TypeScript one, or the bridge to the native core. */
export function join(name: string, world: World, Store: typeof SyncStore): Computer {
  const sync = new Store(world.engine);
  const says = () => sync.records().records;
  return { ...world, name, sync, says, hear: (...others) => sync.exchange(name, others.map((other) => other.says())) };
}
/** Each hears the other until nothing is news to either. */
export function settle(...all: Computer[]) {
  for (let round = 0; round < 8; round++) {
    const changed = all.map((one) => one.hear(...all.filter((other) => other !== one)).changed);
    if (changed.every((count) => count === 0)) return round;
  }
  throw new Error("they never agree");
}
/** What a person would see, without the counters each database keeps for itself. */
export function view({ engine }: Computer) {
  const tasks = engine.listTasks({ status: ["todo", "done", "cancelled", "skipped"] })
    .map(({ version: _v, updatedAt: _u, attachments, ...task }: any) => ({ ...task, attachments: attachments.map((file: any) => file.name).sort() }));
  return {
    tasks: tasks.sort((a: any, b: any) => (a.id < b.id ? -1 : 1)),
    trash: (engine.listTrash() as any[]).map(({ id, title, deletedAt }) => ({ id, title, deletedAt })).sort((a, b) => (a.id < b.id ? -1 : 1)),
    series: engine.listSeries().map(({ version: _v, updatedAt: _u, ...series }: any) => series).sort((a: any, b: any) => (a.id < b.id ? -1 : 1)),
    steps: engine.db.prepare("SELECT task_id, items, subtask_ids FROM task_checklists WHERE items <> '[]' ORDER BY task_id").all(),
    order: engine.ordering().groups,
  };
}

/** Every kind of change on computers that hear each other now and then; they have settled at the end. */
export function history(seed: number, all: Computer[]): Computer[] {
  let state = seed * 7919 + 1;
  const random = (limit: number) => { state = (state * 48271) % 2147483647; return state % limit; };
  for (let step = 0; step < 70; step++) {
    const one = all[random(3)]!, { engine, clock } = one;
    clock.advance(random(4) === 0 ? random(3) * DAY : random(90) * 1000);
    const open = engine.listTasks({ status: ["todo", "done", "cancelled"] }), task = open.length ? open[random(open.length)]! : null, trash = engine.listTrash();
    const day = `2027-01-${String(14 + random(14)).padStart(2, "0")}`;
    switch (random(15)) {
      case 0: case 1: engine.createTask({ title: `任务 ${seed}-${step}`, scheduledDate: day, ...(random(2) ? { reminderAt: `${day}T09:00` } : {}) }); break;
      case 2: engine.createSeries({ title: `重复 ${step}`, rule: random(2) ? { kind: "daily" } : { kind: "monthly", day: 1 + random(28) }, endDate: random(2) ? "2027-02-01" : null }); break;
      case 3: { const active = engine.listSeries({ status: "active" }); if (active.length) engine.stopSeries(active[random(active.length)]!.id); break; }
      case 4: case 5: if (task) engine.updateTask(task.id, { title: `改名 ${step}`, priority: random(2) ? "high" : "low" }); break;
      case 6: if (task) engine.updateTask(task.id, { scheduledDate: day, dueDate: random(2) ? day : null }); break;
      case 7: case 8: if (task) (task.status === "todo" ? engine.completeTask(task.id) : engine.reopenTask(task.id)); break;
      case 9: if (task) engine.deleteTask(task.id); break;
      case 10: if (trash.length) try { engine.restoreTask(trash[0]!.id, trash[0]!.version); } catch { /* the same day is back already */ } break;
      case 11: if (trash.length) engine.purgeTask(trash[0]!.id, trash[0]!.version); break;
      case 12: if (task) engine.updateTask(task.id, { addAttachments: [file(`内容 ${step}`, `${step}.txt`)] }); break;
      case 13: engine.maintain(); engine.ensureSeriesInstances(); break;
      case 14: if (task?.status === "todo") engine.updateTask(task.id, { reminderAt: `${day}T20:00` }); break;
    }
    if (random(3) === 0) one.hear(); // it notices its own changes within seconds
    if (random(4) === 0) {
      const { wanted } = one.hear(...all.filter((other) => other !== one && random(3) > 0));
      for (const { id } of wanted) for (const other of all) { const content = other.sync.content(id); if (content) { one.sync.store(id, content); break; } }
    }
  }
  const latest = Math.max(...all.map((one) => one.clock.now().getTime()));
  for (const one of all) one.clock.advance(latest - one.clock.now().getTime());
  for (const one of all) one.engine.ensureSeriesInstances();
  settle(...all);
  for (const one of all) for (const { id } of one.hear().wanted) for (const other of all) { const content = other.sync.content(id); if (content) { one.sync.store(id, content); break; } }
  settle(...all);
  return all;
}
