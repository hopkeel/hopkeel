import { Fragment, useEffect, useState } from "react";
import { useLocalInfo } from "../features/local/local";
import { useHostOs } from "../features/os/osCache";
import { osName } from "../features/os/osGlyph";
import { useFocused } from "../features/panes/panes";
import { useSessions } from "../state/sessions";
import { duration, finishedLine, percentWords, taskFace, useTasks } from "../features/session/finished";
import { Icon } from "./icons";
import {
  hopStatus,
  hopText,
  isDirect,
  routeLine,
  unverifiedLine,
  useChainHops,
  useProgramTitle,
  useUnverified,
} from "./tabInfo";

/** Hover/focus card for a session tab: status line, the OS once detected, the unverified-change line (M3Signing), then (multi-hop only) hop line and one row per hop, from the session's progress. A split tab shows its focused pane's. */
export function RouteCard({ id, tabId, top, left }: { id: string; tabId: string; top: number; left: number }) {
  const sessionId = useFocused(tabId) ?? tabId;
  const s = useSessions((st) => st.sessions[sessionId]);
  const hops = useChainHops(s?.hostId);
  const cached = useHostOs(s?.hostId);
  const localOs = useLocalInfo((x) => x.info?.os ?? null);
  const program = useProgramTitle(sessionId);
  const unverified = useUnverified(s?.hostId);
  const running = useTasks((st) => !!(st.tasks[sessionId]?.run || st.tasks[sessionId]?.progress));
  if (!s) return null;
  const route = isDirect(s, hops) ? [] : s.progress;
  const os = s.target.local ? localOs : (s.os ?? cached);
  return (
    <div role="tooltip" id={id} className="route-card" style={{ top, left }} data-tauri-drag-region="false">
      <span className="route-status">{routeLine(s, hops)}</span>
      {os && <span className="route-os">{osName(os)}</span>}
      {program && !running && <span className="route-run">Running: {program}</span>}
      {unverified > 0 && (
        <span className="route-unv">
          <Icon name="shieldAlert" />
          {unverifiedLine(unverified)}
        </span>
      )}
      {route.length > 0 && (
        <span className="route-line" aria-hidden="true">
          {route.map((p, i) => (
            <Fragment key={p.hop_index}>
              {i > 0 && <i className="route-seg" data-state={hopStatus(p)} />}
              <i className="node" data-state={hopStatus(p)} />
            </Fragment>
          ))}
        </span>
      )}
      {route.map((p) => (
        <div key={p.hop_index} className="route-hop">
          <i className="node" data-state={hopStatus(p)} aria-hidden="true" />
          <span className="route-name">{p.label}</span>
          <span className="route-note" data-state={hopStatus(p)}>
            {hopText(p)}
          </span>
        </div>
      ))}
      <TaskLines sessionId={sessionId} />
    </div>
  );
}

/** The left bar's card (Task 21): one row's card at a time, beside the row, on hover or keyboard focus; Esc hides it
 * wherever focus is (WCAG 1.4.13). */
export function useRowCard() {
  const [peek, setPeek] = useState<{ id: string; top: number; left: number } | null>(null);
  const shown = peek !== null;
  useEffect(() => {
    if (!shown) return;
    const onEsc = (e: KeyboardEvent) => {
      if (e.key === "Escape") setPeek(null);
    };
    document.addEventListener("keydown", onEsc);
    return () => document.removeEventListener("keydown", onEsc);
  }, [shown]);
  return {
    describedBy: (id: string) => (peek?.id === id ? `route-${id}` : undefined),
    show: (id: string, el: Element | null) => {
      const r = el?.getBoundingClientRect();
      // Whole pixels, beside the row.
      if (r) setPeek({ id, top: Math.round(r.top), left: Math.round(r.right + 8) });
    },
    hide: () => setPeek(null),
    card: peek && <RouteCard id={`route-${peek.id}`} tabId={peek.id} top={peek.top} left={peek.left} />,
  };
}

/** Task 21: what is running and how far along, or how the last command finished. */
function TaskLines({ sessionId }: { sessionId: string }) {
  const t = useTasks((st) => st.tasks[sessionId]);
  // The clock re-renders it each second; opening the card reads the time at once.
  const now = useTasks((st) => st.now);
  useEffect(() => useTasks.setState({ now: Date.now() }), []);
  const since = t?.run?.at ?? t?.progress?.at;
  if (t && since !== undefined) {
    const percent = t.progress?.percent ?? null;
    return (
      <span className="route-task">
        <span>Running {t.run?.command ?? "a command"}</span>
        <span>
          {duration(now - since)} so far
          {percent === null ? "" : `, ${percentWords(percent, taskFace(t, now).state)}`}
        </span>
        {percent === null ? (
          <span>No progress reported</span>
        ) : (
          <span className="route-bar" data-state={taskFace(t, now).state} aria-hidden="true">
            <i style={{ width: `${percent}%` }} />
          </span>
        )}
      </span>
    );
  }
  return t?.done ? <span className="route-task">{finishedLine(t.done, now)}</span> : null;
}
