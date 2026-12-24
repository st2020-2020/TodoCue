import { AnimatePresence, motion } from "motion/react";
import { Icon } from "./icons.js";
import { translate } from "./i18n.js";
import { chord, platform } from "./platform.js";
import { motionTokens } from "./tokens.js";
import type { Task } from "@todocue/shared";
import type { Toast, UndoAction } from "./toast.js";
import type { PanelRoute as Route } from "./panelVisibility.js";

/**
 * The panel's single feedback slot: confirmations, errors and the undo for complete / reorder /
 * reschedule. On list pages it rises from the bottom; elsewhere it drops from the top.
 */
export function PanelToast({ toast, route, reduced, language, undoDisabled, onUndo, onRethink, onDismiss }: {
  toast: Toast | null;
  route: Route;
  reduced: boolean;
  language: string;
  undoDisabled: boolean;
  onUndo: (action: UndoAction) => void;
  onRethink: (task: Task) => void;
  onDismiss: (id: number) => void;
}) {
  const t = translate(language);
  return (
    <AnimatePresence mode={platform === "windows" ? "wait" : "sync"}>
      {toast && (
        <motion.aside
          // On Windows one pill stays and its words change; nothing blinks between two results.
          key={platform === "windows" ? "feedback" : toast.id}
          className={platform === "windows" ? `operation-feedback ${route === "list" ? "" : "is-raised"}` : `toast graphite ${toast.kind === "error" ? "toast-error" : ""} ${route !== "list" && route !== "calendar" ? "toast-top" : ""}`}
          role={toast.kind === "error" ? "alert" : "status"}
          aria-atomic="true"
          style={{ transformOrigin: route !== "list" && route !== "calendar" ? "top" : "bottom" }}
          initial={
            reduced ? { opacity: 0 } : platform === "windows" ? { opacity: 0, y: 12 }
              : { opacity: 0, y: route !== "list" && route !== "calendar" ? -16 : 16, scale: 0.96 }
          }
          animate={{ opacity: 1, y: 0, scale: 1 }}
          exit={
            reduced || platform === "windows"
              ? { opacity: 0, transition: { duration: 0.12 } }
              : { opacity: 0, scale: 0.96, transition: { duration: 0.14, ease: "easeIn" } }
          }
          transition={reduced ? { duration: 0.12 } : platform === "windows" ? { duration: 0.22, ease: [0.2, 0.8, 0.2, 1] } : motionTokens.settle}
        >
          {platform === "windows" && <span className="feedback-symbol" aria-hidden="true">{toast.kind === "error" ? "!" : <Icon name="check" size={13} />}</span>}
          <span className={toast.rethink ? "toast-message is-narrow" : "toast-message"} key={toast.id} title={platform === "windows" ? toast.message : undefined}>{toast.message}</span>
          {toast.rethink && (
            <button className="toast-rethink" onClick={() => { onRethink(toast.rethink!); onDismiss(toast.id); }}>
              {t("rethink")}
            </button>
          )}
          {toast.undo && (
            <button
              className="toast-undo"
              disabled={undoDisabled}
              title={`${t("undo")} (${chord("Z")})`}
              onClick={() => onUndo(toast.undo!)}
            >
              {t("undo")}
            </button>
          )}
          {/* With two answers to give, the words need the room; it leaves by itself. */}
          {!(platform === "windows" && toast.rethink) && <button
            className="toast-close"
            aria-label={t("dismiss")}
            onClick={() => onDismiss(toast.id)}
          >
            <Icon name="close" size={platform === "windows" ? 14 : 10} />
          </button>}
        </motion.aside>
      )}
    </AnimatePresence>
  );
}
