import { copyFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { mergeConfig } from "vitest/config";
import base from "./vitest.config.js";

/** Runs the TypeScript suites against the Rust core (crates/). Build it first: `npm run test:rust`. */
const root = fileURLToPath(new URL(".", import.meta.url));
const bridge = path.join(root, "crates/core-node/bridge.ts");
const library = { win32: "todocue_core_node.dll", darwin: "libtodocue_core_node.dylib" }[process.platform as string] ?? "libtodocue_core_node.so";
copyFileSync(path.join(root, "crates/target/debug", library), path.join(root, "crates/target/core.node"));

const config = mergeConfig(base, {
  plugins: [{
    name: "todocue-rust-core",
    enforce: "pre",
    resolveId(source: string, importer?: string) {
      const from = importer?.replaceAll("\\", "/") ?? "";
      if (source === "../src/index.js" && from.includes("/packages/engine/test/")) return bridge;
      if (!from.includes("/packages/server/")) return;
      return /^\.(\.\/src)?\/(app|workflow|planner|inbox)\.js$/.test(source) ? path.join(root, "crates/core-node/app.ts") : undefined;
    },
  }],
});
(config.resolve!.alias as Record<string, string>)["@todocue/engine"] = bridge;
// The TypeScript host's own half of phone reminders and of syncing; the native ones are tested in crates/todocue-server/test.
config.test!.exclude = ["packages/server/test/phone-delivery.test.ts", "packages/server/test/sync.test.ts", "**/node_modules/**"];
config.test!.include = ["packages/engine/test/**/*.test.ts", "packages/server/test/**/*.test.ts", "crates/core-node/*.test.ts"];
// These spy on methods inside the TypeScript engine. What they protect is tested against the Rust
// core in crates/core-node/scheduler-host.test.ts (the first one is about a cache it does not have).
const internal = [
  "hydrates only changed open tasks and does not expose cached records to callers",
  "runs maintenance when the scheduler starts and when the local day changes",
  "a failing timer tick is logged instead of becoming an unhandled rejection",
  "does no SQL for an idle hour",
  "defers an unanswered cue through a closed window without polling or spinning",
  "rolls over a paused rule in its timezone before the engine's midnight",
  "backs off after planning failures and resumes automatically",
  "rolls back tasks, idempotency and events when a checklist cannot be stored",
  // About the HTTP server itself: crates/todocue-server has its own test for it.
  "replays idle events and keeps one SSE heartbeat only while connected",
];
config.test!.testNamePattern = new RegExp(`^(?!.*(${internal.join("|")}))`);
export default config;
