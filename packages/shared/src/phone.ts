import { z } from "zod";
import { InstantUtc } from "./schemas.js";

/** The service a pasted address belongs to; anything that is not a known host is an ntfy topic. */
export const PhoneChannel = z.enum(["bark", "ntfy", "wecom", "feishu", "dingtalk", "serverchan"]);
export type PhoneChannel = z.infer<typeof PhoneChannel>;

/** What the runtime tells about phone reminders. The address is a secret: only its host and last characters come back. */
export const PhoneSnapshot = z.object({
  enabled: z.boolean(),
  channel: PhoneChannel.nullable(),
  address: z.string().nullable(),
  hideTitles: z.boolean(),
  whenAway: z.boolean(),
  /** Whether this runtime can tell that nobody is at the computer. */
  awaySupported: z.boolean(),
  last: z.object({ at: InstantUtc, ok: z.boolean(), error: z.string().nullable() }).nullable(),
});
export type PhoneSnapshot = z.infer<typeof PhoneSnapshot>;

export const UpdatePhoneInput = z.object({
  enabled: z.boolean(),
  address: z.string().max(500).nullable(),
  hideTitles: z.boolean(),
  whenAway: z.boolean(),
}).partial().strict().refine((input) => Object.keys(input).length > 0, "Provide a change");
export type UpdatePhoneInput = z.infer<typeof UpdatePhoneInput>;
