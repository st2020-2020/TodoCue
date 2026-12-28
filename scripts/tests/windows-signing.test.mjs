import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { test } from "node:test";
import { findSigntool, signatureOf, signFiles, signingPlan, words } from "../windows-signing.mjs";

test("signs nothing without a certificate, and refuses a half-finished setup", () => {
  assert.equal(signingPlan({}), null);
  assert.equal(signFiles(["missing.exe"], {}), false);
  assert.throws(() => signingPlan({ TODOCUE_SIGN_COMMAND: "sign file" }), /%1/);
  assert.throws(() => signingPlan({ TODOCUE_SIGN_THUMBPRINT: "123" }), /40/);
  assert.throws(() => signingPlan({ TODOCUE_SIGN_PFX: "missing.pfx" }), /does not exist/);
  assert.throws(() => signingPlan({ TODOCUE_SIGN_COMMAND: "a %1", TODOCUE_SIGN_THUMBPRINT: "a".repeat(40) }), /only one/);
});

test("puts the file where the command wants it", () => {
  assert.deepEqual(words('"C:/a b/sign.exe" -k key  "%1"'), ["C:/a b/sign.exe", "-k", "key", "%1"]);
  assert.deepEqual(signingPlan({ TODOCUE_SIGN_COMMAND: '"C:/a b/sign.exe" --file=%1' })("C:/x y.exe"), ["C:/a b/sign.exe", ["--file=C:/x y.exe"]]);
  const [program, args] = signingPlan({ TODOCUE_SIGN_THUMBPRINT: "AB ".repeat(20) }, () => "signtool")("a.exe");
  assert.equal(program, "signtool");
  assert.deepEqual(args, ["sign", "/fd", "sha256", "/tr", "http://timestamp.digicert.com", "/td", "sha256", "/sha1", "AB".repeat(20), "/d", "TodoCue", "a.exe"]);
});

const has = (check) => { try { check(); return true; } catch { return false; } };
const ready = process.platform === "win32" && has(findSigntool) && has(() => execFileSync("openssl", ["version"], { stdio: "ignore" }));
// A certificate of our own making, used from a file: nothing is added to the user's certificates.
test("signs a program with a certificate file", { skip: !ready }, () => {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "todocue-signing-"));
  try {
    const at = (name) => path.join(dir, name), openssl = (...args) => execFileSync("openssl", args, { stdio: "ignore", env: { ...process.env, MSYS_NO_PATHCONV: "1" } });
    openssl("req", "-x509", "-newkey", "rsa:2048", "-nodes", "-keyout", at("key.pem"), "-out", at("cert.pem"), "-days", "2", "-subj", "/CN=TodoCue Test", "-addext", "extendedKeyUsage=codeSigning");
    openssl("pkcs12", "-export", "-inkey", at("key.pem"), "-in", at("cert.pem"), "-out", at("test.pfx"), "-passout", "pass:secret word");
    const program = at("a program.exe");
    // Windows knows its own programs by their hash, signed or not; one letter changed and this is nobody's.
    const bytes = fs.readFileSync(path.join(process.env.SystemRoot, "System32", "where.exe"));
    bytes.write("0", bytes.indexOf("DOS mode") + 5);
    fs.writeFileSync(program, bytes);
    assert.equal(signatureOf(program), null);
    const env = { TODOCUE_SIGN_PFX: at("test.pfx"), TODOCUE_SIGN_PFX_PASSWORD: "secret word", TODOCUE_SIGN_TIMESTAMP: "none" };
    assert.equal(signFiles([program], env), true);
    assert.equal(signatureOf(program).signer, "CN=TodoCue Test");
    assert.throws(() => signFiles([program], { ...env, TODOCUE_SIGN_PFX_PASSWORD: "wrong" }), (error) => /Could not sign/.test(error.message) && !error.message.includes("wrong"));
  } finally {
    fs.rmSync(dir, { recursive: true, force: true });
  }
});
