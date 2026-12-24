import fs from "node:fs";
import http from "node:http";
import type { AddressInfo } from "node:net";
import os from "node:os";
import path from "node:path";
import { expect, it, onTestFinished, vi } from "vitest";
import { FakeClock, MemoryNotifier, openDatabase, Scheduler, TaskEngine, updateReminderPolicy } from "@todocue/engine";
import { buildApp } from "../src/app.js";

/**
 * The TypeScript host passing reminders on. The native host has its own version of this part
 * (`crates/todocue-server/src/phone.rs`), tested against the real server in `crates/todocue-server/test`.
 */
async function fixture() {
  const home = fs.mkdtempSync(path.join(os.tmpdir(), "todocue-phone-"));
  const { db, schemaVersion } = openDatabase({ path: ":memory:" });
  const clock = new FakeClock("2027-01-13T02:00:00Z");
  const engine = new TaskEngine({ db, clock, timezone: "Asia/Shanghai" });
  const notifier = new MemoryNotifier();
  const scheduler = new Scheduler({ engine, notifier });
  const logged: string[] = [];
  const logger = { info: () => {}, warn: (line: string) => logged.push(line), error: () => {} };
  const app = buildApp({ engine, notifier, scheduler, token: "test", logger: logger as never, doctorInfo: () => ({ home, databasePath: ":memory:", schemaVersion, baseUrl: "http://test" }) });
  const received: any[] = [];
  let status = 200;
  const service = http.createServer((request, response) => {
    let text = "";
    request.on("data", (chunk) => { text += chunk; });
    request.on("end", () => { received.push(JSON.parse(text)); response.writeHead(status).end("{}"); });
  });
  await new Promise<void>((resolve) => service.listen(0, "127.0.0.1", resolve));
  onTestFinished(async () => {
    await app.close();
    await new Promise((resolve) => service.close(resolve));
    db.close();
    fs.rmSync(home, { recursive: true, force: true });
  });
  const patch = (payload: object) => app.inject({ method: "PATCH", url: "/v1/phone", headers: { authorization: "Bearer test" }, payload });
  await patch({ address: `http://127.0.0.1:${(service.address() as AddressInfo).port}/s3cretTopic`, enabled: true });
  return { home, clock, engine, notifier, scheduler, received, logged, patch, fail: () => { status = 500; } };
}
const at = "2027-01-13T02:10:00Z";

it("passes a reminder on once, with what it says on the computer", async () => {
  const { clock, engine, notifier, scheduler, received } = await fixture();
  engine.createTask({ title: "交报表", project: "财务", priority: "high", reminderAt: at });
  clock.set(at);
  notifier.failNext = "denied";
  await scheduler.tick();
  clock.advance(60_000);
  await scheduler.tick();
  await vi.waitFor(() => expect(received).toHaveLength(1));
  expect(received[0]).toEqual({ topic: "s3cretTopic", title: "交报表", message: "提醒 · 10:10\n项目：财务", priority: 5 });
  // The urgent follow-up five minutes later is for the computer only.
  clock.advance(5 * 60_000);
  await scheduler.tick();
  expect(notifier.delivered.length).toBeGreaterThan(1);
  expect(received).toHaveLength(1);
});

it("sends nothing while off or quiet, and hides titles when asked", async () => {
  const { home, clock, engine, scheduler, received, patch } = await fixture();
  await patch({ hideTitles: true });
  engine.createTask({ title: "秘密", reminderAt: at });
  clock.set(at);
  await scheduler.tick();
  await vi.waitFor(() => expect(received).toHaveLength(1));
  expect(received[0]).toMatchObject({ title: "TodoCue", message: "你有一条新提醒。" });

  await patch({ enabled: false });
  engine.createTask({ title: "关掉以后", reminderAt: "2027-01-13T02:20:00Z" });
  clock.set("2027-01-13T02:20:00Z");
  await scheduler.tick();
  await patch({ enabled: true });
  updateReminderPolicy(home, clock.now(), "Asia/Shanghai", { minutes: 60 });
  engine.createTask({ title: "勿扰", reminderAt: "2027-01-13T02:30:00Z" });
  clock.set("2027-01-13T02:30:00Z");
  await scheduler.tick();
  await new Promise((resolve) => setTimeout(resolve, 50));
  expect(received).toHaveLength(1);
});

it("does not hold up the computer's own reminder, and keeps the address out of the log", async () => {
  const { clock, engine, notifier, scheduler, logged, fail } = await fixture();
  fail();
  engine.createTask({ title: "喝水", reminderAt: at });
  clock.set(at);
  await scheduler.tick();
  expect(notifier.delivered.map((payload) => payload.title)).toEqual(["喝水"]);
  await vi.waitFor(() => expect(logged).toEqual(["phone reminder failed: HTTP 500"]));
});
