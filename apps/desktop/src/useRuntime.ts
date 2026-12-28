import { useEffect, useRef, useState } from "react";
import type { Board } from "@todocue/client";
import type { PeriodicReminder, RuntimeEvent } from "@todocue/shared";
import { retryDelay, shownConnection, usableSnapshot } from "./boardFeed.js";
import { client, lastBoard, reconnectRuntime, subscribe, type ConnectionState } from "./bridge.js";
import { latestBoard } from "./model.js";
import { platform } from "./platform.js";

/** `snapshot`: start from the host's last board, marked `stale` until the runtime answers. */
export function useRuntime(onEvent?: (event: RuntimeEvent) => void, { snapshot = false } = {}) {
  const [board, setBoard] = useState<Board | null>(null);
  const [rules, setRules] = useState<PeriodicReminder[]>([]);
  const [connection, setConnection] = useState<ConnectionState>({
    online: false,
  });
  const [error, setError] = useState<string | null>(null);
  const [revision, setRevision] = useState(0);
  const [current, setCurrent] = useState(false);
  const callback = useRef(onEvent);
  callback.current = onEvent;
  const refresh = useRef<() => Promise<string | null>>(async () => "Runtime is not ready");
  useEffect(() => {
    let stopped = false,
      online = false,
      epoch = 0,
      generation: string | undefined;
    let refreshTimer: ReturnType<typeof setTimeout> | undefined;
    let retryTimer: ReturnType<typeof setTimeout> | undefined;
    let failures = 0;
    let dispose: (() => void) | undefined;
    let pending: Promise<string | null> | undefined,
      dirty = false,
      // A new runtime process (a restart, or on Windows a wake from idle sleep) keeps the board on
      // screen instead of blanking it to "connecting": the next snapshot replaces it outright,
      // since its revision may come from a restored database and be lower.
      replaceNext = false;
    refresh.current = () => {
      dirty = true;
      if (pending) return pending;
      pending = (async () => {
        try {
          do {
            dirty = false;
            const requestEpoch = epoch;
            const [fresh, periodic] = await Promise.all([
              client.board(),
              client.listPeriodicReminders(),
            ]);
            if (!stopped && requestEpoch === epoch) {
              const replace = replaceNext;
              replaceNext = false;
              setBoard((current) => (replace ? fresh : latestBoard(current, fresh)));
              setRules(periodic.reminders);
              setError(null);
              setCurrent(true);
              failures = 0;
              clearTimeout(retryTimer);
            }
          } while (dirty && !stopped);
        } catch (error) {
          const message = error instanceof Error ? error.message : String(error);
          if (!stopped) {
            setError(message);
            // The regular refresh is 30 s away, and a slow start is usually over well before that.
            clearTimeout(retryTimer);
            if (online) retryTimer = setTimeout(() => { if (online) void refresh.current(); }, retryDelay(++failures));
          }
          return message;
        } finally {
          pending = undefined;
        }
        return null;
      })();
      return pending;
    };
    if (snapshot) void lastBoard().then((value) => {
      const saved = usableSnapshot(value);
      if (stopped || !saved) return;
      setBoard((current) => {
        if (current) return current;
        replaceNext = true;
        return saved;
      });
    }).catch(() => undefined);
    void subscribe(
      (event) => {
        if (stopped) return;
        if (event.type === "runtime.started") {
          epoch++;
          replaceNext = true;
        }
        setRevision((value) => value + 1);
        callback.current?.(event);
        if (!refreshTimer)
          refreshTimer = setTimeout(() => {
            refreshTimer = undefined;
            void refresh.current();
          }, 150);
      },
      (state) => {
        if (stopped) return;
        if (state.generation && state.generation !== generation) {
          generation = state.generation;
          epoch++;
          replaceNext = true;
        }
        online = state.online;
        setConnection(state);
        if (state.online) void refresh.current();
      },
    )
      .then((stop) => {
        if (stopped) stop();
        else dispose = stop;
      })
      .catch((error) => {
        if (!stopped) setError(String(error));
      });
    const refreshVisible = () => {
      if (online && (platform !== "windows" || !document.hidden)) void refresh.current();
    };
    const timer = setInterval(refreshVisible, 30000);
    if (platform === "windows") document.addEventListener("visibilitychange", refreshVisible);
    return () => {
      stopped = true;
      epoch++;
      dispose?.();
      clearTimeout(refreshTimer);
      clearTimeout(retryTimer);
      clearInterval(timer);
      if (platform === "windows") document.removeEventListener("visibilitychange", refreshVisible);
    };
  }, []);
  return {
    board,
    /** Showing the saved board; the runtime has not answered yet. */
    stale: !!board && !current,
    rules,
    connection: shownConnection(connection, error, current),
    revision,
    error,
    // Automatic refreshes report errors through state; explicit reconnection must also reject.
    refresh: async () => { await refresh.current(); },
    reconnect: async () => {
      await reconnectRuntime();
      const error = await refresh.current();
      if (error !== null) throw new Error(error);
    },
  };
}
