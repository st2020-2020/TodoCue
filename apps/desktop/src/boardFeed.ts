import type { Board } from "@todocue/client";
import type { ConnectionState } from "./bridge.js";

/** The host's saved board, if it can stand in until the runtime answers: whole, and from today. */
export function usableSnapshot(value: unknown, now = new Date()): Board | null {
  const board = value as Board | null | undefined;
  if (!board?.context?.today || !board.context.timezone || !board.ordering || !board.today?.items ||
      !board.today.completed || !board.next || !Array.isArray(board.all)) return null;
  try {
    // Yesterday's board would show yesterday's plan as today's.
    const today = new Intl.DateTimeFormat("en-CA", { timeZone: board.context.timezone }).format(now);
    return today === board.context.today ? board : null;
  } catch {
    return null;
  }
}

/** Wait before asking again after the nth failure in a row, up to the regular 30 s refresh. */
export function retryDelay(failures: number): number {
  return Math.min(30_000, 1000 * 2 ** Math.max(1, failures));
}

/** Not connected yet, and nothing has failed: the host gives a reason with every failure. */
export const isStarting = (connection: ConnectionState) => !connection.online && !connection.message;

/**
 * What the panel shows as its connection. The event stream can be up (or a Windows runtime
 * asleep, which counts as online) while the board cannot be loaded. With no current board that is
 * offline to the person looking at it: say why and offer Retry instead of "connecting" forever.
 */
export function shownConnection(connection: ConnectionState, error: string | null, current: boolean): ConnectionState {
  return connection.online && error && !current ? { ...connection, online: false, message: error } : connection;
}
