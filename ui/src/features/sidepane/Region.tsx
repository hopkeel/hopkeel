import { PanelBoundary } from "../../app/PanelBoundary";
import { Separator } from "./Separator";
import { SIZE_MAX, SIZE_MIN } from "./useSidePane";
import type { SideView, SideViewCtx } from "./views";
import { IconButton } from "../../app/icons";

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
          <IconButton icon="maximize" label={maxLabel} className="sp-max" onClick={on.onMax} />
          <IconButton icon="close" label={`Close ${view.title}`} onClick={on.onClose} />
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
