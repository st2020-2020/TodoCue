import { z } from "zod";
import { DateString, IanaTimezone, InstantUtc, TaskStatus } from "./schemas.js";

const count = z.number().int().nonnegative();

/** One week, Monday to Sunday: what got done, where the focused time went and what kept being put off. */
export const WeekReview = z.object({
  from: DateString,
  to: DateString,
  today: DateString,
  timezone: IanaTimezone,
  days: z.array(z.object({ date: DateString, completed: count, focusMinutes: count })).length(7),
  completed: count,
  created: count,
  focusMinutes: count,
  /** The week before; up to the same weekday while the week is still running, so the two compare. */
  previous: z.object({ completed: count, focusMinutes: count }),
  /** The busiest first; `null` is no project. */
  projects: z.array(z.object({ project: z.string().nullable(), completed: count, focusMinutes: count })),
  /** In the order they were finished. */
  done: z.array(z.object({ id: z.string(), title: z.string(), project: z.string().nullable(), completedAt: InstantUtc })),
  /** Put off during the week, the most often first; `total` counts every time so far. */
  deferred: z.array(z.object({ id: z.string(), title: z.string(), status: TaskStatus, count, total: count })),
});
export type WeekReview = z.infer<typeof WeekReview>;
