import type { ReactNode } from "react";
import { Icon } from "./icons";

export type CellState = "ok" | "failed" | "live";
const ICON = { ok: "check", failed: "cross", live: "spinner" } as const;

/** A-08 status cell: icon plus text; colour is never the only signal (A-07). The spinner turns only when motion is
 * allowed (app.css). */
export function StatusCell({ state, children }: { state: CellState; children: ReactNode }) {
  return (
    <span className="status-cell" data-state={state}>
      <Icon name={ICON[state]} className={state === "live" ? "status-spin" : undefined} />
      {children}
    </span>
  );
}
