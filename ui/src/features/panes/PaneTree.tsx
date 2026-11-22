import { useRef, type CSSProperties } from "react";
import { useShallow } from "zustand/shallow";
import { tabSessions, useSessions } from "../../state/sessions";
import { Rail } from "../rail/Rail";
import { SidePane } from "../sidepane/SidePane";
import { useMaxView, useSideCtx } from "../sidepane/useSidePane";
import type { SideViewCtx } from "../sidepane/views";
import { BroadcastBar, useBroadcast } from "./Broadcast";
import { Pane } from "./Pane";
import { layout, useFocused, usePanes, type PaneBox } from "./panes";
import { Splitter } from "./Splitter";
import { useInShownView } from "../split/split";
import "./panes.css";

const EPS = 1e-6;
const HALF_GAP = 3; // half the 6 px separator
/** A pane's box, inset by half a separator on each side that borders another pane. */
export function place(b: Pick<PaneBox, "x" | "y" | "w" | "h">): CSSProperties {
  const [l, r, t, btm] = [b.x > EPS, b.x + b.w < 1 - EPS, b.y > EPS, b.y + b.h < 1 - EPS].map((x) =>
    x ? HALF_GAP : 0,
  );
  return {
    left: `calc(${b.x * 100}% + ${l}px)`,
    top: `calc(${b.y * 100}% + ${t}px)`,
    width: `calc(${b.w * 100}% - ${(l ?? 0) + (r ?? 0)}px)`,
    height: `calc(${b.h * 100}% - ${(t ?? 0) + (btm ?? 0)}px)`,
  };
}

/**
 * A terminal tab: its panes, side pane and rail. The side pane and rail follow the focused pane (P1). Every pane is
 * rendered in one flat list keyed by session id, in opening order, and placed from the tree, so splitting, moving or
 * closing a pane never remounts another one's terminal (R-19).
 */
export function PaneTree({ tabId }: { tabId: string }) {
  const area = useRef<HTMLDivElement>(null);
  const ids = useSessions(useShallow((s) => tabSessions(s.sessions, tabId)));
  const tree = usePanes((s) => s.trees[tabId]);
  const focused = useFocused(tabId);
  const targets = useBroadcast(tabId);
  const sideCtx = useSideCtx(tabId);
  // A maximized view hides the panes (kept mounted: the terminals and their sessions live in them).
  // In a split view (owner R4) the side pane isn't drawn, so the terminals always show.
  const inView = useInShownView(tabId);
  const hidden = useMaxView(sideCtx) !== null && !inView;
  const only = ids[0];
  const { panes, splitters } = tree
    ? layout(tree)
    : { panes: only ? [{ sessionId: only, x: 0, y: 0, w: 1, h: 1 }] : [], splitters: [] };
  const boxes = new Map(panes.map((p) => [p.sessionId, p]));
  const split = panes.length > 1;
  return (
    <div className="tv-wrap">
      <div className="panes" hidden={hidden}>
        <BroadcastBar tabId={tabId} />
        <div className="panes-area" ref={area}>
          {ids.map((id) => {
            const box = boxes.get(id);
            return box ? (
              <Pane
                key={id}
                tabId={tabId}
                sessionId={id}
                style={place(box)}
                split={split}
                focused={id === focused}
                broadcast={targets.includes(id)}
              />
            ) : null;
          })}
          {splitters.map((b) => (
            <Splitter key={b.path.join("") || "root"} tabId={tabId} box={b} area={area} />
          ))}
        </div>
      </div>
      {focused && <TabSide sessionId={focused} ctx={sideCtx} />}
      {focused && <TabRail tabId={tabId} sessionId={focused} />}
    </div>
  );
}

// The side pane and rail select the focused pane's session themselves, so its events re-render them, not every pane (R-11).
function TabSide({ sessionId, ctx }: { sessionId: string; ctx: SideViewCtx }) {
  const title = useSessions((x) => x.sessions[sessionId]?.title);
  return title === undefined ? null : <SidePane ctx={ctx} tabTitle={title} />;
}
function TabRail({ tabId, sessionId }: { tabId: string; sessionId: string }) {
  const s = useSessions((x) => x.sessions[sessionId]);
  return s ? <Rail tabId={tabId} hostId={s.hostId} session={s} /> : null;
}
