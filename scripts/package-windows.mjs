import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { execFileSync } from "node:child_process";
import { checkRelease, checkVersions } from "./release.mjs";
import { buildWindowsInstallers, windowsInstallerPlan } from "./windows-bundler.mjs";
import { signatureOf, signingPlan } from "./windows-signing.mjs";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
if (process.platform !== "win32" || !["x64", "arm64"].includes(process.arch)) throw new Error("Build on a Windows x64 or ARM64 runner");
const version = checkVersions(root);
const plan = windowsInstallerPlan(version, process.arch, process.argv.slice(2));
if (process.argv.includes("--release")) checkRelease(root, process.env.GITHUB_REF_TYPE === "tag" ? process.env.GITHUB_REF_NAME : undefined);
const signed = signingPlan(process.env) !== null;
const arch = process.arch, target = `${arch === "arm64" ? "aarch64" : "x86_64"}-pc-windows-msvc`;
const native = path.join(root, "apps/desktop/src-tauri");
function run(command, args, opts = {}) { execFileSync(command, args, { cwd: root, stdio: "inherit", ...opts }); }
/** The licences of the libraries compiled into the runtime and the command line. */
function notices() {
  const { packages, resolve } = JSON.parse(execFileSync("cargo", ["metadata", "--format-version", "1", "--locked", "--offline", "--filter-platform", target, "--manifest-path", path.join(root, "crates/Cargo.toml")], { encoding: "utf8", maxBuffer: 1 << 28 }));
  const byId = new Map(packages.map(item => [item.id, item])), nodes = new Map(resolve.nodes.map(node => [node.id, node]));
  const used = new Set(), queue = packages.filter(item => ["todocue-server", "todocue-cli"].includes(item.name)).map(item => item.id);
  for (let id = queue.pop(); id; id = queue.pop()) {
    if (used.has(id)) continue;
    used.add(id);
    queue.push(...nodes.get(id).deps.filter(dep => dep.dep_kinds.some(({ kind }) => kind === null)).map(dep => dep.pkg));
  }
  return [...used].map(id => byId.get(id)).filter(item => item.source).sort((a, b) => a.name.localeCompare(b.name)).map(item => {
    const directory = path.dirname(item.manifest_path);
    const texts = fs.readdirSync(directory).filter(name => /^(licen[cs]e|copying|notice)/i.test(name) && fs.statSync(path.join(directory, name)).isFile());
    return [`${item.name} ${item.version} (${item.license ?? "see below"})`, item.repository, ...texts.map(name => fs.readFileSync(path.join(directory, name), "utf8").trim())].filter(Boolean).join("\n\n");
  }).join(`\n\n${"=".repeat(80)}\n\n`) + "\n";
}
const npm = path.join(path.dirname(process.execPath), "node_modules/npm/bin/npm-cli.js");
run(process.execPath, [npm, "run", "desktop:build"]);
const staging = path.join(native, "target/staged");
fs.rmSync(staging, { recursive: true, force: true }); fs.mkdirSync(staging, { recursive: true });
// The runtime and the command line are native programs (crates/). The C runtime goes inside every
// program: a PC without the Visual C++ redistributable must run them too.
const built = path.join(root, "crates/target/windows-package", target, "release");
run("cargo", ["build", "--release", "--locked", "--manifest-path", path.join(root, "crates/Cargo.toml"), "--target", target, "-p", "todocue-server", "-p", "todocue-cli", "--bins"],
  { env: { ...process.env, RUSTFLAGS: "-C target-feature=+crt-static", CARGO_TARGET_DIR: path.join(root, "crates/target/windows-package") } });
run("cargo", ["build", "--release", "--locked", "--manifest-path", path.join(native, "Cargo.toml"), "--target", target, "--bin", "TodoCueNotifier"],
  { env: { ...process.env, STATIC_VCRUNTIME: "true" } });
const binaries = path.join(staging, "binaries"); fs.mkdirSync(binaries);
for (const [name, from] of [["todocue-cli", built], ["todocue-runtime", built], ["TodoCueNotifier", path.join(native, "target", target, "release")]]) {
  const program = path.join(from, `${name}.exe`);
  if (/vcruntime140/i.test(fs.readFileSync(program, "latin1"))) throw new Error(`${name}.exe needs the Visual C++ redistributable`);
  fs.copyFileSync(program, path.join(binaries, `${name}-${target}.exe`));
}
if (execFileSync(path.join(built, "todocue-cli.exe"), ["--version"], { encoding: "utf8" }).trim() !== version) throw new Error("crates/ has another version than package.json");
fs.cpSync(path.join(root, "skills/todocue"), path.join(staging, "skills/todocue"), { recursive: true });
fs.writeFileSync(path.join(staging, "THIRD-PARTY-NOTICES.txt"), notices());
await buildWindowsInstallers({ root, target, npm, plan, signed });
for (const { name } of plan) {
  const signature = signatureOf(path.join(root, "apps/desktop/build", name));
  if (signed && !signature) throw new Error(`${name} came out unsigned`);
  console.log(signature ? `${name}: signed by ${signature.signer}${signature.stamped ? "" : ", without a timestamp"}` : `${name}: not signed`);
}
