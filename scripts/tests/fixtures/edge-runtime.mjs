// The runtime the Windows app ships, with four reminders that have just fired together. Prints its
// data directory, waits for the native test to act on them, then checks what was stored.
import assert from "node:assert/strict";
import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { startServer } from "../../../crates/todocue-server/test/launch.mjs";

const home = mkdtempSync(join(tmpdir(), "todocue-native-reminders-"));
const server = await startServer({ home, env: { TODOCUE_TZ: "UTC" } });
const call = async (method, route, body) => {
  const response = await fetch(`${server.baseUrl}/v1${route}`, { method, headers: { Authorization: `Bearer ${server.token}`, "Content-Type": "application/json" }, body: body && JSON.stringify(body) });
  assert.ok(response.ok, `${route}: ${response.status}`);
  return response.json();
};
try {
  const { today: scheduledDate } = await call("GET", "/context");
  const reminderAt = new Date(Date.now() + 1500).toISOString(), now = Date.parse(reminderAt);
  const tasks = [];
  for (const index of [0, 1, 2, 3]) tasks.push((await call("POST", "/tasks", { title: `Edge sample ${index}`, scheduledDate, reminderAt, priority: index === 0 ? "high" : "none" })).task);
  for (const until = Date.now() + 10_000; (await call("GET", "/desktop/state")).unhandled.length < 4;) {
    assert.ok(Date.now() < until, "The reminders did not fire");
    await new Promise(resolve => setTimeout(resolve, 50));
  }
  process.stdout.write(home + "\n");
  await new Promise((resolve, reject) => {
    const timeout = setTimeout(() => reject(new Error("Native test timed out")), 30_000);
    process.stdin.once("end", () => { clearTimeout(timeout); resolve(); });
    process.stdin.resume();
  });
  const stored = await Promise.all(tasks.map(async ({ id }) => (await call("GET", `/tasks/${id}`)).task));
  assert.equal(stored[0].status, "done");
  assert.equal(stored.filter(task => task.status === "todo").length, 3);
  assert.ok(stored.every(task => task.version === 2 && task.scheduledDate === scheduledDate));
  // Snoozed from the moment of the click, a few seconds after they fired.
  const minutes = stored.slice(1).map(task => (Date.parse(task.reminderAt) - now) / 60_000).sort((left, right) => left - right);
  for (const [index, expected] of [10, 17, 60].entries()) assert.ok(minutes[index] >= expected - 0.05 && minutes[index] < expected + 0.5, `${minutes}`);
  assert.equal((await call("GET", "/desktop/state")).unhandled.length, 0);
} finally {
  await server.stop();
  rmSync(home, { recursive: true, force: true, maxRetries: 5, retryDelay: 100 });
}
