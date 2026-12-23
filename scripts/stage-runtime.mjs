import fs from "node:fs";
import path from "node:path";

export const runtimePackages = ["shared", "client", "engine", "server", "cli"];
/** NSIS omits npm's Windows workspace junctions. Use ordinary entrypoints while
 * retaining the packages/ module URLs used to locate the runtime and helpers. */
export function materializeWorkspaceLinks(destination) {
  for (const name of runtimePackages) {
    const source = path.join(destination, "packages", name);
    const target = path.join(destination, "node_modules", "@todocue", name);
    fs.rmSync(target, { recursive: true, force: true });
    fs.cpSync(source, target, { recursive: true });
    fs.writeFileSync(path.join(target, "dist/index.js"), `export * from "../../../../packages/${name}/dist/index.js";\n`);
  }
}
/** Stage just the locked runtime, without pulling React/Tauri into the background service. */
export function stageRuntime(root, destination) {
  fs.mkdirSync(destination, { recursive: true });
  const pkg = JSON.parse(fs.readFileSync(path.join(root, "package.json"), "utf8"));
  const lock = JSON.parse(fs.readFileSync(path.join(root, "package-lock.json"), "utf8"));
  pkg.workspaces = ["packages/*"];
  lock.packages[""].workspaces = pkg.workspaces;
  delete lock.packages["apps/desktop"];
  delete lock.packages["node_modules/@todocue/desktop"];
  fs.writeFileSync(path.join(destination, "package.json"), JSON.stringify(pkg, null, 2) + "\n");
  fs.writeFileSync(path.join(destination, "package-lock.json"), JSON.stringify(lock, null, 2) + "\n");
  for (const name of runtimePackages) {
    for (const file of ["package.json", "dist"]) {
      const target = path.join(destination, "packages", name, file);
      fs.mkdirSync(path.dirname(target), { recursive: true });
      fs.cpSync(path.join(root, "packages", name, file), target, { recursive: true });
    }
  }
}

/**
 * The Windows runtime as one ES module (plus a lazily loaded chunk for `todocue mcp`) instead of
 * the workspace and ~3,000 node_modules files. Every cold start (and the runtime restarts each time
 * it wakes from idle sleep) used to open hundreds of small files, each one scanned by antivirus:
 * seconds on a slow PC. Only better-sqlite3 stays a package, for its native addon.
 *
 * The bundle sits where the workspace entry was, runtime/packages/cli/dist/index.js, and its chunks
 * beside it: the installer hooks, the CLI shim and the scheduled task start that path, and
 * runtimeRoot() finds the runtime three directories above whichever file it is compiled into.
 */
export async function bundleRuntime(root, destination, prebuild) {
  const { build } = await import("esbuild");
  const pkg = JSON.parse(fs.readFileSync(path.join(root, "package.json"), "utf8"));
  const cli = path.join(destination, "packages", "cli");
  const result = await build({
    entryPoints: [path.join(root, "packages/cli/dist/index.js")],
    outdir: path.join(cli, "dist"),
    chunkNames: "[name]-[hash]",
    bundle: true,
    splitting: true,
    format: "esm",
    platform: "node",
    target: "node24",
    external: ["better-sqlite3"],
    // Bundled CommonJS dependencies call require(); an ES module has none of its own.
    banner: { js: "import { createRequire as __todocueRequire } from 'node:module'; const require = __todocueRequire(import.meta.url);" },
    legalComments: "none",
    metafile: true,
    logLevel: "warning",
  });
  const manifest = { name: pkg.name, version: pkg.version, private: true, type: "module", license: pkg.license };
  fs.writeFileSync(path.join(destination, "package.json"), JSON.stringify(manifest, null, 2) + "\n");
  fs.writeFileSync(path.join(cli, "package.json"), JSON.stringify({ ...manifest, name: "@todocue/cli" }, null, 2) + "\n");

  const sqlite = path.join(root, "node_modules/better-sqlite3"), sqliteTarget = path.join(destination, "node_modules/better-sqlite3");
  const addon = path.join(sqlite, "prebuilds", `${prebuild}.node`);
  if (!fs.existsSync(addon)) throw new Error(`better-sqlite3 has no prebuilt addon for ${prebuild}`);
  for (const file of ["package.json", "LICENSE", "lib"]) fs.cpSync(path.join(sqlite, file), path.join(sqliteTarget, file), { recursive: true });
  fs.mkdirSync(path.join(sqliteTarget, "prebuilds"), { recursive: true });
  fs.copyFileSync(addon, path.join(sqliteTarget, "prebuilds", `${prebuild}.node`));

  // The bundle no longer carries each dependency's own LICENSE file: collect them into one notice.
  const packages = new Map([["better-sqlite3", sqlite]]);
  for (const input of Object.keys(result.metafile.inputs)) {
    const match = /^(.*node_modules[\\/](?:@[^\\/]+[\\/])?[^\\/]+)[\\/]/.exec(input);
    if (match) packages.set(match[1].replace(/^.*node_modules[\\/]/, "").replace(/\\/g, "/"), path.resolve(root, match[1]));
  }
  const notices = [...packages].sort(([a], [b]) => a.localeCompare(b)).map(([name, directory]) => {
    const { version, license } = JSON.parse(fs.readFileSync(path.join(directory, "package.json"), "utf8"));
    const file = fs.readdirSync(directory).find(entry => /^(licen[cs]e|copying)(\.|$)/i.test(entry));
    const text = file ? fs.readFileSync(path.join(directory, file), "utf8").trim() : `License: ${license ?? "see package"}`;
    return `${name}@${version}\n${"-".repeat(name.length + version.length + 1)}\n${text}\n`;
  });
  fs.writeFileSync(path.join(destination, "THIRD-PARTY-NOTICES.txt"), `TodoCue runtime: third-party software\n\n${notices.join("\n")}`);
  return { packages: [...packages.keys()].sort() };
}
