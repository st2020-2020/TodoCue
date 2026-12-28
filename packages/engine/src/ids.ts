import { createHash, randomBytes } from "node:crypto";

const ALPHABET = "0123456789abcdefghjkmnpqrstvwxyz"; // crockford-ish, lowercase, no i/l/o/u

function randomToken(len: number): string {
  const bytes = randomBytes(len);
  let out = "";
  for (let i = 0; i < len; i++) out += ALPHABET[(bytes[i] as number) % 32];
  return out;
}

export const newTaskId = (): string => `t_${randomToken(14)}`;
/** The same on every computer: each one generates the instances of a synced series by itself. */
export function occurrenceTaskId(seriesId: string, date: string): string {
  const digest = createHash("sha256").update(`${seriesId}:${date}`).digest();
  return `t_${Array.from(digest.subarray(0, 14), (byte) => ALPHABET[byte % 32]).join("")}`;
}
export const newSeriesId = (): string => `s_${randomToken(14)}`;
export const newReminderId = (): string => `r_${randomToken(14)}`;
export const newSecret = (): string => randomToken(40);
