import type { FastifyInstance } from "fastify";
import { z } from "zod";
import { phoneAccepted, phonePush, phoneSettings, phoneSnapshot, phoneTest, updatePhone, type PhonePush, type PhoneResult } from "@todocue/engine";
import { API_PREFIX, ErrorCodes, TodoCueError, UpdatePhoneInput } from "@todocue/shared";
import type { AppOptions } from "./app.js";

/** Reminders remembered, so a retried or repeated delivery does not reach the phone twice. */
const REMEMBERED = 200;

async function post({ url, body }: PhonePush): Promise<void> {
  const reply = await fetch(url, {
    method: "POST", body, headers: { "Content-Type": "application/json; charset=utf-8" },
    redirect: "error", signal: AbortSignal.timeout(15_000),
  }).catch((error: unknown) => {
    const cause = (error as { cause?: { code?: unknown } }).cause?.code;
    throw new Error(typeof cause === "string" ? cause : "no answer");
  });
  phoneAccepted(reply.status, (await reply.text()).slice(0, 4096));
}

export function registerPhone(app: FastifyInstance, opts: AppOptions): void {
  const { home } = opts.doctorInfo();
  const seen = new Set<string>();
  let last: PhoneResult = null;
  const snapshot = () => phoneSnapshot(phoneSettings(home), last);
  const send = async (push: PhonePush) => {
    try {
      await post(push);
      last = { at: opts.engine.nowIso(), ok: true, error: null };
    } catch (error) {
      last = { at: opts.engine.nowIso(), ok: false, error: (error as Error).message };
      throw error;
    }
  };

  opts.scheduler?.onReminder(({ payload, urgent, keys }) => {
    if (keys.every((key) => seen.has(key))) return;
    const push = phonePush(home, payload, urgent);
    if (!push) return;
    for (const key of keys) seen.add(key);
    for (const key of [...seen].slice(0, Math.max(0, seen.size - REMEMBERED))) seen.delete(key);
    // Never the address: whoever reads the log could write to the phone.
    void send(push).catch((error: Error) => opts.logger?.warn(`phone reminder failed: ${error.message}`));
  });

  const path = `${API_PREFIX}/phone`;
  app.get(path, async () => snapshot());
  app.patch(path, async (request) => {
    updatePhone(home, UpdatePhoneInput.parse(request.body));
    return snapshot();
  });
  app.post(`${path}/test`, async (request) => {
    const { language } = z.object({ language: z.enum(["zh-CN", "en"]).optional() }).strict().parse(request.body ?? {});
    try {
      await send(phoneTest(home, language === "en"));
    } catch (error) {
      if (error instanceof TodoCueError) throw error;
      throw new TodoCueError(ErrorCodes.UNAVAILABLE, (error as Error).message);
    }
    return snapshot();
  });
}
