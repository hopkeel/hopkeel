import { Menu } from "@base-ui/react/menu";
import { useRef, type KeyboardEvent } from "react";
import { OPEN_DIALOG } from "../prompts/dialog";
import { Region } from "./Region";
import { Separator } from "./Separator";
import {
  WIDTH_MAX,
  WIDTH_MIN,
  addView,
  closeAll,
  closeView,
  resizeRegions,
  setMax,
  setWidth,
  usePane,
} from "./useSidePane";
import { availableViews, listSideViews, type SideViewCtx } from "./views";
import "./sidepane.css";

const STEP = 16;
const ROW_STEP = 5;
/** An open menu owns Esc (Base UI closes it); the pane must not also restore. */
const OPEN_OVERLAY = `${OPEN_DIALOG}, [role="menu"][data-open]`;

function AddView({ ctx, open }: { ctx: SideViewCtx; open: string[] }) {
  const views = availableViews(ctx);
  return (
    <Menu.Root>
      <Menu.Trigger className="sp-btn">+ Add view</Menu.Trigger>
      <Menu.Portal>
        <Menu.Positioner className="rcard-menu-pos" align="start" sideOffset={3} collisionPadding={0}>
          <Menu.Popup className="rcard-menu">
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
  const { tabId } = ctx;
  const pane = usePane(tabId);
  const base = useRef(0);
  if (!pane.open) return null;
  const { width, regions, max } = pane;
  const maxTitle = max ? listSideViews().find((v) => v.id === max)?.title : null;
  const onKeyDown = (e: KeyboardEvent) => {
    if (e.key !== "Escape" || !max || e.defaultPrevented) return;
    if (e.target instanceof Element && e.target.closest('[role="menu"]')) return;
    if (document.querySelector(OPEN_OVERLAY)) return;
    e.preventDefault();
    setMax(tabId, null);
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
        onDrag={(dx) => setWidth(tabId, base.current - dx)}
      />
      {/* oxlint-disable-next-line jsx-a11y/no-noninteractive-element-interactions -- Esc is handled for focus inside the pane; the region itself is not a control */}
      <section
        aria-label="Views"
        className="sp"
        data-max={!!max || undefined}
        style={max ? undefined : { width }}
        onKeyDown={onKeyDown}
      >
        <div className="sp-head">
          {maxTitle && (
            <span className="sp-maxnote">
              {tabTitle} › {maxTitle} · <span className="sp-esc">Esc</span> restores
            </span>
          )}
          <AddView ctx={ctx} open={regions.map((r) => r.viewId)} />
          <span className="sp-grow" />
          <button className="sp-ib" aria-label="Close all views" title="Close all views" onClick={() => closeAll(ctx)}>
            <svg width="12" height="12" viewBox="0 0 12 12" aria-hidden="true">
              <path d="M2.5 2.5l7 7M9.5 2.5l-7 7" stroke="currentColor" strokeWidth="1.5" strokeLinecap="round" />
            </svg>
          </button>
        </div>
        <div className="sp-regions">
          {regions.map((r, i) => {
            const view = listSideViews().find((v) => v.id === r.viewId);
            if (!view || (view.available && !view.available(ctx))) return null;
            return (
              <Region
                key={r.viewId}
                view={view}
                ctx={ctx}
                size={r.size}
                index={i}
                aboveSize={regions[i - 1]?.size ?? 0}
                hiddenByMax={!!max && max !== r.viewId}
                maximized={max === r.viewId}
                onMax={() => setMax(tabId, max === r.viewId ? null : r.viewId)}
                onClose={() => closeView(ctx, r.viewId)}
                onStep={(dir) => resizeRegions(tabId, i - 1, dir * ROW_STEP)}
                onDragStart={() => (base.current = regions[i - 1]?.size ?? 0)}
                onDrag={(dy) => {
                  const h = document.querySelector(`[data-region="${r.viewId}"]`)?.parentElement?.clientHeight || 1;
                  const cur = regions[i - 1]?.size ?? 0;
                  resizeRegions(tabId, i - 1, base.current + (dy / h) * 100 - cur);
                }}
              />
            );
          })}
          {regions.length === 0 && <p className="sp-empty">No views open. Use Add view to open one.</p>}
        </div>
      </section>
    </>
  );
}
