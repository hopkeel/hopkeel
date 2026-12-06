import { Fragment, useEffect, useLayoutEffect, useRef, type FocusEvent, type MouseEvent, type RefObject } from "react";
import { create } from "zustand";
import { useLocalInfo } from "../features/local/local";
import { useHostOs } from "../features/os/osCache";
import { osName } from "../features/os/osShape";
import { useFocused } from "../features/panes/panes";
import { useSessions } from "../state/sessions";
import { duration, finishedLine, percentWords, taskFace, useTasks } from "../features/session/finished";
import { HostPen, IdentityLine, staysWithCard, useHopHost } from "./RouteEdit";
import type { ChainProgressDto } from "../bindings";
import { hopStatus, hopText, isDirect, routeLine, useChainHops, useProgramTitle } from "./tabInfo";

/** Where a leave or blur went (the card stays when it went between the tab and its card). */
export type Leave = { readonly relatedTarget: EventTarget | null };

/** Hover/focus card for a session tab: status line, the OS once detected, then (multi-hop only) hop line and one row per hop, from the session's progress, then the identity line. A split tab shows its focused pane's.
 * A saved host's names carry a pencil (owner, 2026-12-05): the card stays while the pointer or focus is in it
 * (`onLeave` decides), and Esc in it goes back to the tab. */
export function RouteCard({
  id,
  tabId,
  top,
  left,
  side = "below",
  onLeave,
}: {
  id: string;
  tabId: string;
  top: number;
  left: number;
  /** Below a top tab, or beside a left row: where the pointer's bridge from the tab sits. */
  side?: "below" | "beside";
  /** The pointer or focus left the card (to anywhere: the handler keeps it when that is its tab). */
  onLeave?: (e: Leave) => void;
}) {
  const sessionId = useFocused(tabId) ?? tabId;
  const s = useSessions((st) => st.sessions[sessionId]);
  const hops = useChainHops(s?.hostId);
  const cached = useHostOs(s?.hostId);
  const localOs = useLocalInfo((x) => x.info?.os ?? null);
  const program = useProgramTitle(sessionId);
  const running = useTasks((st) => !!(st.tasks[sessionId]?.run || st.tasks[sessionId]?.progress));
  const ref = useRef<HTMLDivElement>(null);
  // Inside the window: a card that would run past the bottom moves up (measured after each render: its lines change).
  useLayoutEffect(() => {
    const el = ref.current;
    if (!el) return;
    const max = window.innerHeight - el.offsetHeight - 8;
    el.style.top = `${Math.round(Math.max(8, Math.min(top, max)))}px`;
  });
  if (!s) return null;
  const route = isDirect(s, hops) ? [] : s.progress;
  // No row for the destination yet (direct, connecting through a jump, or failed at one): its pencil sits on the
  // status line, so the host itself is always editable from here.
  const reached = route.some((p) => p.hop_index >= hops - 1);
  const os = s.target.local ? localOs : (s.os ?? cached);
  const leave = (e: MouseEvent | FocusEvent) => onLeave?.(e);
  return (
    <>
      {/* oxlint-disable-next-line jsx-a11y/no-noninteractive-element-interactions -- pointer and focus leaving the card hide it, and Esc in it returns to its tab; its pencils are buttons */}
      <div
        ref={ref}
        role="group"
        aria-label="Route"
        id={id}
        className="route-card"
        data-side={side}
        style={{ top, left }}
        data-tauri-drag-region="false"
        onMouseLeave={leave}
        onBlur={(e) => !e.currentTarget.contains(e.relatedTarget) && leave(e)}
        onKeyDown={(e) => {
          if (e.key !== "Escape") return;
          // Back to the tab; the strip's own Esc then hides the card.
          document.getElementById(`tab-${tabId}`)?.focus();
        }}
      >
        <span className="route-status">
          {routeLine(s, hops)}
          {!reached && <HostPen hostId={s.hostId} />}
        </span>
        {os && <span className="route-os">{osName(os)}</span>}
        {program && !running && <span className="route-run">Running: {program}</span>}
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
          <HopRow key={p.hop_index} p={p} hostId={s.hostId} />
        ))}
        <IdentityLine hostId={s.hostId} />
        <TaskLines sessionId={sessionId} />
      </div>
      <CardText id={`${id}-text`} card={ref} />
    </>
  );
}

/** The card's words without its pencils' names (review M6): `hidden`, it is what the tab's `aria-describedby`
 * points at, since a description read from the card itself would list "Edit bastion…". Beside the card, not in it,
 * so the card's own text stays its own; kept in step with it by a MutationObserver (the task line's clock updates without the card re-rendering). */
function CardText({ id, card: cardRef }: { id: string; card: RefObject<HTMLDivElement | null> }) {
  const ref = useRef<HTMLSpanElement>(null);
  useLayoutEffect(() => {
    const self = ref.current;
    const card = cardRef.current;
    if (!self || !card) return;
    const copy = () => {
      const words: string[] = [];
      const walk = document.createTreeWalker(card, NodeFilter.SHOW_TEXT);
      for (let n = walk.nextNode(); n; n = walk.nextNode()) {
        const at = n.parentElement;
        if (!at || at.closest("button, [aria-hidden=true]")) continue;
        const t = n.textContent?.trim();
        if (t) words.push(t);
      }
      const text = words.join(" ");
      if (self.textContent !== text) self.textContent = text;
    };
    copy();
    const watch = new MutationObserver(copy);
    watch.observe(card, { subtree: true, childList: true, characterData: true });
    return () => watch.disconnect();
  }, [cardRef]);
  return <span ref={ref} id={id} hidden />;
}

/** One hop of the route: its node, name (with its pencil while that host may be edited here) and state. */
function HopRow({ p, hostId }: { p: ChainProgressDto; hostId: string | null }) {
  const hop = useHopHost(hostId, p.hop_index, p.label);
  return (
    <div className="route-hop">
      <i className="node" data-state={hopStatus(p)} aria-hidden="true" />
      <span className="route-name">
        {p.label}
        <HostPen hostId={hop} />
      </span>
      <span className="route-note" data-state={hopStatus(p)}>
        {hopText(p)}
      </span>
    </div>
  );
}

/** The left bar's card (Task 21): one row's card at a time, beside the row, on hover or keyboard focus. Kept in its own
 * store so a hover re-renders the card and the row it describes, not every row. */
const useRowPeek = create<{ peek: { id: string; top: number; left: number } | null }>(() => ({ peek: null }));
export const rowCard = {
  show: (id: string, el: Element) => {
    const r = el.getBoundingClientRect();
    // Whole pixels, beside the row (RouteCard keeps it inside the window).
    useRowPeek.setState({ peek: { id, top: Math.round(r.top), left: Math.round(r.right + 8) } });
  },
  /** Hides it, unless the pointer or focus went between the row and its card. */
  hide: (e?: Leave) => {
    const peek = useRowPeek.getState().peek;
    if (peek && staysWithCard(e?.relatedTarget, peek.id)) return;
    useRowPeek.setState({ peek: null });
  },
};
/** The row's `aria-describedby` while its card shows. */
export const useRowDescribedBy = (id: string) =>
  useRowPeek((s) => (s.peek?.id === id ? `route-${id}-text` : undefined));
/** Where the card renders; Esc hides it wherever focus is (WCAG 1.4.13). Unmounted (the bar collapsed), it hides. */
export function RowCardHost() {
  const peek = useRowPeek((s) => s.peek);
  const shown = peek !== null;
  useEffect(() => () => rowCard.hide(), []);
  useEffect(() => {
    if (!shown) return;
    const onEsc = (e: KeyboardEvent) => {
      if (e.key === "Escape") rowCard.hide();
    };
    document.addEventListener("keydown", onEsc);
    return () => document.removeEventListener("keydown", onEsc);
  }, [shown]);
  return (
    peek && (
      <RouteCard
        id={`route-${peek.id}`}
        tabId={peek.id}
        top={peek.top}
        left={peek.left}
        side="beside"
        onLeave={rowCard.hide}
      />
    )
  );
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
