import { Menu } from "@base-ui/react/menu";
import { useEffect, useRef, useState, type KeyboardEvent } from "react";
import { OPEN_DIALOG } from "../prompts/dialog";
import { Region } from "./Region";
import { Separator } from "./Separator";
import {
  WIDTH_MAX,
  WIDTH_MIN,
  addView,
  closeAll,
  closeView,
  fitWidth,
  focusTerminal,
  pairShare,
  persistWidth,
  resizeRegions,
  setMax,
  setWidth,
  shownRegions,
  useMaxView,
  usePane,
  usePaneOpen,
} from "./useSidePane";
import { availableViews, listSideViews, type SideViewCtx } from "./views";
import "./sidepane.css";
import { Icon, IconButton } from "../../app/icons";
import { useMenu } from "../../app/menus";

const STEP = 16;
const ROW_STEP = 5;
/** An open menu owns Esc (Base UI closes it); the pane must not also restore. */
const OPEN_OVERLAY = `${OPEN_DIALOG}, [role="menu"][data-open]`;

function AddView({ ctx, open }: { ctx: SideViewCtx; open: string[] }) {
  const views = availableViews(ctx);
  const menu = useMenu();
  return (
    <Menu.Root {...menu.root}>
      <Menu.Trigger className="sp-btn">
        <Icon name="add" />
        Add view
      </Menu.Trigger>
      <Menu.Portal>
        <Menu.Positioner className="rcard-menu-pos" align="start" sideOffset={3} collisionPadding={0}>
          <Menu.Popup finalFocus={menu.finalFocus} className="rcard-menu">
            {views.length === 0 && (
              <Menu.Item className="rcard-mi" disabled>
                No views available yet
              </Menu.Item>
            )}
            {views.map((v) => (
              <Menu.Item
                key={v.id}
                className="rcard-mi"
                disabled={open.includes(v.id)}
                onClick={() => addView(ctx, v.id)}
              >
                {v.title}
                {v.provider && <kbd>{v.provider}</kbd>}
              </Menu.Item>
            ))}
          </Menu.Popup>
        </Menu.Positioner>
      </Menu.Portal>
    </Menu.Root>
  );
}

/** The column beside a tab's canvas: separator, header, and resizable view regions. Renders nothing while closed. */
export function SidePane({ ctx, tabTitle }: { ctx: SideViewCtx; tabTitle: string }) {
  return usePaneOpen(ctx.tabId) ? <OpenPane ctx={ctx} tabTitle={tabTitle} /> : null;
}

function OpenPane({ ctx, tabTitle }: { ctx: SideViewCtx; tabTitle: string }) {
  const { tabId } = ctx;
  const { width: stored, regions } = usePane(tabId);
  const max = useMaxView(ctx);
  const base = useRef(0);
  const section = useRef<HTMLElement>(null);
  const rows = useRef<HTMLDivElement>(null);
  const restoreBtn = useRef<HTMLButtonElement>(null);
  // Room for the pane and canvas: what the two share (the rail and window size change it), plus the separator.
  const [room, setRoom] = useState<number | null>(null);
  // Eases open once, as it mounts (motion.css); a hidden tab shown again must not replay it.
  const [opening, setOpening] = useState(true);
  useEffect(() => {
    const el = section.current;
    const done = (e: Event) => e.target === el && setOpening(false);
    el?.addEventListener("animationend", done);
    return () => el?.removeEventListener("animationend", done);
  }, []);
  useEffect(() => {
    const el = section.current;
    const row = el?.parentElement;
    if (!el || !row || typeof ResizeObserver === "undefined") return;
    // The canvas is the pane layout beside it (PaneTree's .panes, inside .tv-wrap).
    const canvas = row.querySelector<HTMLElement>(":scope > .panes");
    const sep = () => row.querySelector<HTMLElement>(":scope > .sp-vdiv")?.offsetWidth ?? 0;
    const measure = () => setRoom((canvas?.offsetWidth ?? 0) + el.offsetWidth + sep());
    measure();
    const ro = new ResizeObserver(measure);
    ro.observe(row);
    ro.observe(el);
    if (canvas) ro.observe(canvas);
    return () => ro.disconnect();
  }, []);
  const width = fitWidth(stored, room);
  const shown = shownRegions(regions, ctx);
  const maxTitle = max ? listSideViews().find((v) => v.id === max)?.title : null;
  const afterFrame = (f: () => void) => requestAnimationFrame(f);
  // Focus handoff: the focused Maximize or Restore button is replaced, so move focus to its counterpart.
  const restore = () => {
    const was = max;
    const inHeader = !!section.current?.querySelector(".sp-maxhead")?.contains(document.activeElement);
    setMax(tabId, null);
    if (inHeader)
      afterFrame(() => section.current?.querySelector<HTMLElement>(`[data-region="${was}"] .sp-max`)?.focus());
  };
  const maximize = (viewId: string) => {
    setMax(tabId, viewId);
    // Esc only reaches the pane if focus is inside it, and the Maximize button just went away.
    afterFrame(() => restoreBtn.current?.focus());
  };
  const onKeyDown = (e: KeyboardEvent) => {
    if (e.key !== "Escape" || !max || e.defaultPrevented) return;
    if (e.target instanceof Element && e.target.closest('[role="menu"]')) return;
    if (document.querySelector(OPEN_OVERLAY)) return;
    e.preventDefault();
    restore();
  };
  // The focused close button is about to unmount: move focus to the terminal first.
  const closeLast = (close: () => void) => {
    focusTerminal(tabId);
    close();
  };
  return (
    <>
      <Separator
        orientation="vertical"
        label="Resize views"
        now={width}
        min={WIDTH_MIN}
        max={WIDTH_MAX}
        hidden={!!max}
        onStep={(dir) => setWidth(tabId, width - dir * STEP)}
        onDragStart={() => (base.current = width)}
        onDrag={(dx) => setWidth(tabId, base.current - dx, false)}
        onDragEnd={() => persistWidth(tabId)}
      />
      {/* oxlint-disable-next-line jsx-a11y/no-noninteractive-element-interactions -- Esc is handled for focus inside the pane; the region itself is not a control */}
      <section
        ref={section}
        aria-label="Views"
        className="sp"
        data-max={!!max || undefined}
        data-opening={opening || undefined}
        style={max ? undefined : { width }}
        onKeyDown={onKeyDown}
      >
        {maxTitle ? (
          <div className="sp-head sp-maxhead">
            <span className="sp-maxnote">{tabTitle}</span>
            <span className="sp-maxnote">›</span>
            <span className="sp-rtitle">{maxTitle}</span>
            <span className="sp-grow" />
            {/* A-08 rule 3: the maximized header's one action, so icon + text (Esc shown as its hint). */}
            <button
              ref={restoreBtn}
              className="sp-btn sp-restore"
              aria-label="Restore"
              aria-keyshortcuts="Escape"
              onClick={restore}
            >
              <Icon name="restore" />
              Restore <span className="sp-esc">Esc</span>
            </button>
          </div>
        ) : (
          <div className="sp-head">
            <AddView ctx={ctx} open={regions.map((r) => r.viewId)} />
            <span className="sp-grow" />
            <IconButton icon="close" label="Close all views" onClick={() => closeLast(() => closeAll(ctx))} />
          </div>
        )}
        <div ref={rows} className="sp-regions">
          {shown.map((r, i) => {
            const view = listSideViews().find((v) => v.id === r.viewId);
            const above = shown[i - 1];
            if (!view) return null;
            return (
              <Region
                key={r.viewId}
                view={view}
                ctx={ctx}
                size={r.size}
                pairPct={above ? pairShare(above.size, r.size) : null}
                hiddenByMax={!!max && max !== r.viewId}
                maximized={max === r.viewId}
                onMax={() => maximize(r.viewId)}
                onClose={() =>
                  (shown.length === 1 ? closeLast : (f: () => void) => f())(() => closeView(ctx, r.viewId))
                }
                onStep={(dir) =>
                  above && resizeRegions(tabId, above.viewId, r.viewId, (dir * ROW_STEP * (above.size + r.size)) / 100)
                }
                onDragStart={() => (base.current = above?.size ?? 0)}
                onDrag={(dy) => {
                  const h = rows.current?.clientHeight || 1;
                  if (above) resizeRegions(tabId, above.viewId, r.viewId, base.current + (dy / h) * 100 - above.size);
                }}
              />
            );
          })}
          {shown.length === 0 && <p className="sp-empty">No views open. Use Add view to open one.</p>}
        </div>
      </section>
    </>
  );
}
