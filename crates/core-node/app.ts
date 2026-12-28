/**
 * Stands in for `packages/server/src/app.ts` (and the route modules some tests register alone):
 * Fastify only carries bytes, and the Rust service answers. The timer below is the host's one job
 * for the service, as the scheduler's timer in bridge.ts is for reminders.
 */
import Fastify, { type FastifyInstance, type FastifyReply } from "fastify";
import type { RuntimeEvent } from "@todocue/shared";
import { bindFocusEngine, type TaskEngine } from "./bridge.js";

const frame = (event: RuntimeEvent) => `id: ${event.seq}\nevent: ${event.type}\ndata: ${JSON.stringify(event)}\n\n`;

/** What the server does with WinHTTP. */
async function push({ url, body }: { url: string; body: string }) {
  const reply = await fetch(url, { method: "POST", body, headers: { "Content-Type": "application/json" }, redirect: "error" });
  return { status: reply.status, text: await reply.text() };
}

function attach(app: FastifyInstance, opts: any, fixed: Record<string, string> = {}): void {
  const engine = opts.engine as TaskEngine;
  const info = opts.doctorInfo?.() ?? { home: "", databasePath: "", schemaVersion: 0, baseUrl: "" };
  const token = opts.token ?? "attached";
  const service = engine.service("new", { ...info, token }) as number;
  opts.scheduler?.setReminderHome(info.home);
  let timer: NodeJS.Timeout | undefined, next: number | null = null, closed = false, started = false;
  const pending = new Set<Promise<void>>();
  const call = (method: string, args: object = {}) => {
    const { result, next: due, log } = engine.service(method, { service, ...args });
    for (const line of log) opts.logger?.warn(line);
    next = due;
    arm();
    return result;
  };
  function arm() {
    clearTimeout(timer);
    timer = undefined;
    if (closed || !started || next === null) return;
    timer = setTimeout(() => (next !== null && next <= engine.now().getTime() ? work() : arm()), Math.max(1, Math.min(next - engine.now().getTime(), 60_000)));
    timer.unref?.();
  }
  const attempt = async (work: () => Promise<unknown>) => { try { return { ok: (await work()) ?? null }; } catch (error) { return { error: (error as Error).message }; } };
  const copy = async (job: number) => {
    await new Promise((resolve) => setImmediate(resolve));
    const error = call("copy", { job });
    if (error) throw new Error(error);
  };
  function work() {
    for (const chore of call("chores") as { id: number; payload?: any; copy?: number }[]) {
      const done = attempt(() => (chore.copy ? copy(chore.copy) : opts.notifier.deliver(chore.payload)))
        .then((answer) => { if (engine.db.open) call("choreDone", { chore: chore.id, answer }); }).catch(() => {});
      pending.add(done);
      void done.finally(() => pending.delete(done));
    }
  }
  opts.notifier?.bindToastActions?.(info.home, (payload: unknown) => {
    const grant = info.home ? call("grant", { payload }) : null;
    return grant ? { tickets: grant.tickets, revoke: () => call("revoke", { grant: grant.id }) } : undefined;
  });

  const streams = new Set<FastifyReply>();
  const unsubscribe = engine.onEvent((event: RuntimeEvent) => {
    for (const stream of streams) stream.raw.write(frame(event));
    if (!settling) { settling = true; try { call("settle"); if (started && next !== null && next <= engine.now().getTime()) queueMicrotask(() => { if (!closed) work(); }); } finally { settling = false; } }
  });
  let settling = false;
  let unbind = () => {};
  app.addHook("onReady", async () => { started = true; if (info.home) unbind = bindFocusEngine(info.home, engine); call("start"); if (next !== null && next <= engine.now().getTime()) work(); });
  app.addHook("preClose", async () => { for (const stream of streams) stream.raw.end(); streams.clear(); });
  app.addHook("onClose", async () => {
    closed = true;
    clearTimeout(timer);
    unsubscribe();
    unbind();
    await Promise.all(pending);
    if (engine.db.open) engine.service("close", { service });
  });

  app.removeAllContentTypeParsers();
  app.addContentTypeParser("*", { parseAs: "buffer" }, (_request, body, done) => done(null, body));
  app.route({
    method: ["GET", "POST", "PATCH", "PUT", "DELETE"], url: "/*", bodyLimit: 64 * 1024 * 1024,
    handler: async (request, reply) => {
      const headers = Object.entries({ ...request.headers, ...fixed }).flatMap(([key, value]) => (typeof value === "string" ? [[key, value]] : []));
      if (request.ip && !["127.0.0.1", "::1", "::ffff:127.0.0.1"].includes(request.ip)) return reply.code(401).send(); // the host only listens here
      const delivering = () => !!opts.scheduler?.isTicking;
      let step = call("handle", {
        method: request.method, url: request.url, headers, body: Buffer.isBuffer(request.body) ? request.body.toString("base64") : "",
        checks: request.url.startsWith("/v1/doctor") ? (await opts.extraChecks?.()) ?? [] : [],
        clockwork: { lastTick: opts.scheduler?.lastTickStartedAt ?? null, nextTick: opts.scheduler?.nextTickAt ?? null, delivering: delivering() },
      });
      while (step.ask) {
        const { ask, value, then } = step;
        const answer = await attempt(() => (ask === "copy" ? copy(value) : ask === "deliver" ? opts.notifier.deliver(value) : ask === "push" ? push(value) : opts.notifier[ask]()));
        step = call("resume", { then, answer, delivering: delivering() });
      }
      if (step.events) {
        reply.raw.writeHead(200, { "Content-Type": "text/event-stream; charset=utf-8", "Cache-Control": "no-cache, no-transform", Connection: "keep-alive" });
        reply.raw.write(step.events);
        streams.add(reply);
        reply.raw.once("close", () => streams.delete(reply));
        return reply.hijack();
      }
      reply.code(step.status);
      for (const [name, value] of step.headers) reply.header(name, value);
      return reply.send(Buffer.from(step.body, "base64"));
    },
  });
}

export function buildApp(opts: any): FastifyInstance {
  const app = Fastify({ logger: false });
  attach(app, opts);
  return app;
}
export const registerWorkflow = (app: FastifyInstance, opts: any) => attach(app, opts);
const open = (app: FastifyInstance, opts: any) => attach(app, opts, { authorization: `Bearer ${opts.token ?? "attached"}` });
export { open as registerPlanner, open as registerInbox };
