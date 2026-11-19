import { PanelBoundary } from "../../app/PanelBoundary";
import { Separator } from "./Separator";
import { SIZE_MAX, SIZE_MIN } from "./useSidePane";
import type { SideView, SideViewCtx } from "./views";

type Props = {
  view: SideView;
  ctx: SideViewCtx;
  size: number;
  /** Share (%) of this region's pair with the shown region above; null for the first. */
  pairPct: number | null;
  /** Another region is maximized: stay mounted but hidden (R-19). */
  hiddenByMax: boolean;
  maximized: boolean;
  onMax: () => void;
  onClose: () => void;
  onStep: (dir: -1 | 1) => void;
  onDragStart: () => void;
  onDrag: (dy: number) => void;
};

const X = (
  <svg width="12" height="12" viewBox="0 0 12 12" aria-hidden="true">
    <path d="M2.5 2.5l7 7M9.5 2.5l-7 7" stroke="currentColor" strokeWidth="1.5" strokeLinecap="round" />
  </svg>
);
export const RESTORE = (
  <svg width="14" height="14" viewBox="0 0 14 14" aria-hidden="true">
    <path
      d="M6 2v4H2M8 12V8h4M6 6 2 2M8 8l4 4"
      fill="none"
      stroke="currentColor"
      strokeWidth="1.5"
      strokeLinecap="round"
      strokeLinejoin="round"
    />
  </svg>
);
const MAX = (
  <svg width="14" height="14" viewBox="0 0 14 14" aria-hidden="true">
    <path
      d="M8 2h4v4M6 12H2V8M12 2 8 6M2 12l4-4"
      fill="none"
      stroke="currentColor"
      strokeWidth="1.5"
      strokeLinecap="round"
      strokeLinejoin="round"
    />
  </svg>
);

/** Runs the view's own code; both calls sit inside a boundary or a catch so a throw never reaches the tab (R-16). */
function ViewBody({ view, ctx, maximized }: { view: SideView; ctx: SideViewCtx; maximized: boolean }) {
  return view.render({ ...ctx, maximized });
}
function Subtitle({ view, ctx }: { view: SideView; ctx: SideViewCtx }) {
  try {
    return view.subtitle?.(ctx) ?? null;
  } catch {
    return null;
  }
}

export function Region({ view, ctx, size, pairPct, hiddenByMax, maximized, ...on }: Props) {
  const maxLabel = `Maximize ${view.title}`;
  return (
    <div
      className="sp-region"
      data-region={view.id}
      hidden={hiddenByMax}
      style={{ flex: maximized ? "1 1 0" : `${size} 1 0` }}
    >
      {pairPct !== null && !maximized && (
        <Separator
          orientation="horizontal"
          label="Resize regions"
          now={pairPct}
          min={SIZE_MIN}
          max={SIZE_MAX}
          onStep={on.onStep}
          onDragStart={on.onDragStart}
          onDrag={on.onDrag}
        />
      )}
      {!maximized && (
        <div className="sp-rhead">
          <span className="sp-rtitle">{view.title}</span>
          <span className="sp-rsub">
            {/* A subtitle may be a component (Files' path): its own boundary keeps a throw out of the tab (R-16). */}
            <PanelBoundary fallback={null}>
              <Subtitle view={view} ctx={ctx} />
            </PanelBoundary>
          </span>
          <button className="sp-ib" aria-label={maxLabel} title={maxLabel} onClick={on.onMax}>
            {MAX}
          </button>
          <button className="sp-ib" aria-label={`Close ${view.title}`} title="Close" onClick={on.onClose}>
            {X}
          </button>
        </div>
      )}
      <div className="sp-rbody">
        <PanelBoundary>
          <ViewBody view={view} ctx={ctx} maximized={maximized} />
        </PanelBoundary>
      </div>
    </div>
  );
}
