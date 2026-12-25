// Authenticode signing for the Windows installers. Without any of these settings nothing is signed,
// as before. One of:
//   TODOCUE_SIGN_COMMAND     a program and its arguments, with %1 for the file (cloud signing services)
//   TODOCUE_SIGN_THUMBPRINT  a certificate in the user's store or on a hardware token
//   TODOCUE_SIGN_PFX         a certificate file, with TODOCUE_SIGN_PFX_PASSWORD
// `node scripts/windows-signing.mjs FILE...` signs; Tauri's bundler calls it for the app, the programs
// beside it, the uninstaller and the installer.
import { execFileSync } from "node:child_process";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const TIMESTAMP = "http://timestamp.digicert.com";

/** Splits a command line; double quotes hold spaces together. */
export function words(line) {
  return [...line.matchAll(/"([^"]*)"|(\S+)/g)].map((match) => match[1] ?? match[2]);
}

/** How to sign a file, as `[program, arguments]`, or null when no certificate is set up. */
export function signingPlan(env, signtool = findSigntool) {
  const { TODOCUE_SIGN_COMMAND: command, TODOCUE_SIGN_THUMBPRINT: thumbprint, TODOCUE_SIGN_PFX: pfx, TODOCUE_SIGN_PFX_PASSWORD: password } = env;
  const chosen = [command, thumbprint, pfx].filter(Boolean).length;
  if (!chosen) return null;
  if (chosen > 1) throw new Error("Set only one of TODOCUE_SIGN_COMMAND, TODOCUE_SIGN_THUMBPRINT and TODOCUE_SIGN_PFX");
  if (command) {
    const [program, ...args] = words(command);
    if (!args.some((arg) => arg.includes("%1"))) throw new Error("TODOCUE_SIGN_COMMAND needs %1 where the file goes");
    return (file) => [program, args.map((arg) => arg.replaceAll("%1", file))];
  }
  if (thumbprint && !/^[0-9a-f]{40}$/i.test(thumbprint.replaceAll(" ", ""))) throw new Error("TODOCUE_SIGN_THUMBPRINT must be 40 hexadecimal digits");
  if (pfx && !fs.existsSync(pfx)) throw new Error("TODOCUE_SIGN_PFX does not exist");
  // Without a timestamp every installer stops being trusted on the day the certificate runs out.
  const stamp = env.TODOCUE_SIGN_TIMESTAMP === "none" ? [] : ["/tr", env.TODOCUE_SIGN_TIMESTAMP || TIMESTAMP, "/td", "sha256"];
  const certificate = thumbprint ? ["/sha1", thumbprint.replaceAll(" ", "")] : ["/f", pfx, ...password ? ["/p", password] : []];
  return (file) => [signtool(), ["sign", "/fd", "sha256", ...stamp, ...certificate, "/d", "TodoCue", file]];
}

export function findSigntool(kits = path.join(process.env["ProgramFiles(x86)"] ?? "C:/Program Files (x86)", "Windows Kits/10/bin")) {
  const arch = process.arch === "arm64" ? "arm64" : "x64";
  const found = (fs.existsSync(kits) ? fs.readdirSync(kits) : []).filter((name) => /^10\./.test(name))
    .sort((a, b) => b.localeCompare(a, "en", { numeric: true })).map((name) => path.join(kits, name, arch, "signtool.exe")).find(fs.existsSync);
  if (!found) throw new Error("signtool.exe not found: install the Windows SDK");
  return found;
}

/** Signs the files, or does nothing without a certificate. Never prints the command: it may hold a password. */
export function signFiles(files, env = process.env) {
  const plan = signingPlan(env);
  if (!plan) return false;
  for (const file of files) {
    const [program, args] = plan(file);
    try {
      execFileSync(program, args, { stdio: ["ignore", "ignore", "pipe"] });
    } catch (error) {
      throw new Error(`Could not sign ${path.basename(file)}: ${String(error.stderr ?? "").trim() || `exit code ${error.status}`}`);
    }
    console.log(`Signed ${path.basename(file)}`);
  }
  return true;
}

/** Who signed it and whether Windows accepts that here; `null` when it is not signed. */
export function signatureOf(file) {
  const script = "$s = Get-AuthenticodeSignature -LiteralPath $env:TODOCUE_FILE; @{ status = [string]$s.Status; signer = $s.SignerCertificate.Subject; stamped = [bool]$s.TimeStamperCertificate } | ConvertTo-Json";
  // A PowerShell 7 parent leaves its own module path behind, which Windows PowerShell cannot load.
  const { PSModulePath: _modules, ...env } = process.env;
  const found = JSON.parse(execFileSync("powershell.exe", ["-NoProfile", "-NonInteractive", "-Command", script], { encoding: "utf8", env: { ...env, TODOCUE_FILE: file } }));
  return found.signer ? found : null;
}

if (process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  const files = process.argv.slice(2);
  if (!files.length) throw new Error("Give the files to sign");
  if (!signFiles(files)) console.log("No signing certificate is set up; nothing was signed");
}
