import { createCipheriv, createDecipheriv, createHmac, randomBytes, randomUUID, scryptSync } from "node:crypto";
import { gunzipSync, gzipSync } from "node:zlib";
import type { SyncErrorCode } from "@todocue/shared";

/**
 * What leaves the computer is unreadable without the passphrase: `vault.json` holds the salt and a
 * test that a passphrase is the right one, every other file is AES-256-GCM over gzip. A file's own
 * path is part of what is authenticated, so one cannot be passed off as another.
 */
export class SyncError extends Error {
  constructor(readonly code: SyncErrorCode, detail: string) {
    super(detail);
  }
}

const FORMAT = 1;
const MAGIC = Buffer.from("TCS1");
const NONCE = 12, TAG = 16;
const CHECK = "TodoCue";
const KDF = { N: 32768, r: 8, p: 1 };
/** Nothing here is anywhere near this large; a file that is did not come from TodoCue. */
const MAX_PLAIN = 256 * 1024 * 1024;

interface VaultFile {
  format: number;
  id: string;
  kdf: { name: string; N: number; r: number; p: number; salt: string };
  check: string;
}

export class Vault {
  /** `key` is what the passphrase turned into: 32 bytes to encrypt with, 32 for names. */
  constructor(readonly id: string, readonly key: Buffer) {}

  static create(passphrase: string): { vault: Vault; file: Buffer } {
    const salt = randomBytes(16);
    const vault = new Vault(randomUUID(), derive(passphrase, salt, KDF));
    const file: VaultFile = { format: FORMAT, id: vault.id, kdf: { name: "scrypt", ...KDF, salt: salt.toString("base64") },
      check: vault.seal("vault.json", Buffer.from(CHECK)).toString("base64") };
    return { vault, file: Buffer.from(`${JSON.stringify(file, null, 2)}\n`) };
  }

  static open(file: Buffer, passphrase: string): Vault {
    let saved: VaultFile;
    try {
      saved = JSON.parse(file.toString("utf8")) as VaultFile;
      if (typeof saved.format !== "number") throw new Error();
    } catch {
      throw new SyncError("other", "vault.json is damaged");
    }
    if (saved.format > FORMAT || saved.kdf?.name !== "scrypt") throw new SyncError("newer", `format ${saved.format}`);
    const { N, r, p, salt } = saved.kdf;
    if (![N, r, p].every(Number.isInteger) || N > 1 << 20 || r > 32 || p > 16) throw new SyncError("other", "vault.json is damaged");
    const vault = new Vault(saved.id, derive(passphrase, Buffer.from(salt, "base64"), { N, r, p }));
    if (vault.unseal("vault.json", Buffer.from(saved.check, "base64"))?.toString() !== CHECK) throw new SyncError("passphrase", "wrong passphrase");
    return vault;
  }

  seal(path: string, plain: Buffer): Buffer {
    const nonce = randomBytes(NONCE);
    const cipher = createCipheriv("aes-256-gcm", this.key.subarray(0, 32), nonce).setAAD(Buffer.from(path));
    return Buffer.concat([MAGIC, nonce, cipher.update(gzipSync(plain)), cipher.final(), cipher.getAuthTag()]);
  }

  /** Null when it is not (yet) a whole file sealed with this passphrase. */
  unseal(path: string, sealed: Buffer): Buffer | null {
    if (sealed.length < MAGIC.length + NONCE + TAG || !sealed.subarray(0, 4).equals(MAGIC)) return null;
    try {
      const cipher = createDecipheriv("aes-256-gcm", this.key.subarray(0, 32), sealed.subarray(4, 4 + NONCE)).setAAD(Buffer.from(path));
      cipher.setAuthTag(sealed.subarray(-TAG));
      return gunzipSync(Buffer.concat([cipher.update(sealed.subarray(4 + NONCE, -TAG)), cipher.final()]), { maxOutputLength: MAX_PLAIN });
    } catch {
      return null;
    }
  }

  /** An attachment's name says nothing about it, but is the same on every computer. */
  fileName(sha256: string): string {
    return createHmac("sha256", this.key.subarray(32)).update(sha256).digest("hex").slice(0, 40);
  }
}

function derive(passphrase: string, salt: Buffer, { N, r, p }: { N: number; r: number; p: number }): Buffer {
  return scryptSync(passphrase, salt, 64, { N, r, p, maxmem: 256 * N * r });
}
