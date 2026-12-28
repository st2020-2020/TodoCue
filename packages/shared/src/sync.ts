import { z } from "zod";
import { InstantUtc } from "./schemas.js";

/** Why the last sync did not work, as something the person can act on. */
export const SyncErrorCode = z.enum([
  /** The folder is not there or cannot be written. */
  "folder",
  /** Nobody answered at that address. */
  "offline",
  /** User name or password refused. */
  "auth",
  /** Not the passphrase the other computers use. */
  "passphrase",
  /** Another computer runs a newer version of TodoCue. */
  "newer",
  /** No room left. */
  "full",
  "other",
]);
export type SyncErrorCode = z.infer<typeof SyncErrorCode>;

export const SyncDevice = z.object({
  id: z.string(),
  name: z.string(),
  /** When it last had something to say. */
  at: InstantUtc.nullable(),
  /** This computer. */
  self: z.boolean(),
  /** Its clock is minutes ahead of this one, so its changes win when they should not. */
  clockAhead: z.boolean(),
});
export type SyncDevice = z.infer<typeof SyncDevice>;

/** Syncing with other computers. Passphrase, password and key are never told. */
export const SyncSnapshot = z.object({
  kind: z.enum(["folder", "webdav"]).nullable(),
  /** The folder, or the address without what is secret about it. */
  place: z.string().nullable(),
  user: z.string().nullable(),
  working: z.boolean(),
  /** The last time everything went through. */
  lastAt: InstantUtc.nullable(),
  error: z.object({ code: SyncErrorCode, detail: z.string() }).nullable(),
  devices: z.array(SyncDevice),
  /** Attachments still on their way to this computer. */
  waitingFiles: z.number().int(),
  /** Cloud folders found on this computer, while syncing is off. */
  suggestions: z.array(z.object({ name: z.string(), folder: z.string() })),
});
export type SyncSnapshot = z.infer<typeof SyncSnapshot>;

const Passphrase = z.string().min(8).max(200);
export const ConnectSyncInput = z.discriminatedUnion("kind", [
  z.object({ kind: z.literal("folder"), folder: z.string().trim().min(1).max(1000), passphrase: Passphrase }).strict(),
  z.object({
    kind: z.literal("webdav"), url: z.string().trim().min(1).max(500), user: z.string().trim().max(200), password: z.string().max(500), passphrase: Passphrase,
  }).strict(),
]);
export type ConnectSyncInput = z.infer<typeof ConnectSyncInput>;
