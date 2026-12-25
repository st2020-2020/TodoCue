import { expect, it } from "vitest";
import * as typescript from "../../packages/engine/src/index.js";
import { START, history, join, view } from "../../packages/engine/test/sync-computers.js";
import * as native from "./bridge.js";

/** A Mac and a Windows PC run different programs; what one writes, the other has to understand. */
it.each(Array.from({ length: Number(process.env.SYNC_SEEDS ?? 8) }, (_, seed) => seed))("both runtimes agree in the end, whatever happened (%i)", (seed) => {
  const make = (name: string, core: any) => {
    const clock = new typescript.FakeClock(START);
    const { db } = core.openDatabase({ path: ":memory:" });
    return join(name, { clock, engine: new core.TaskEngine({ db, clock, timezone: "Asia/Shanghai" }) }, core.SyncStore);
  };
  const [first, ...rest] = history(seed + 100, [make("a", typescript), make("b", native), make("c", seed % 2 ? native : typescript)]).map(view);
  for (const other of rest) expect(other).toEqual(first);
});
