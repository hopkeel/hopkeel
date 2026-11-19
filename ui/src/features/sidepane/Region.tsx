import { PanelBoundary } from "../../app/PanelBoundary";
import { Separator } from "./Separator";
import { SIZE_MAX, SIZE_MIN } from "./useSidePane";
import type { SideView, SideViewCtx } from "./views";

type Props = {
  view: SideView;
  ctx: SideViewCtx;
  size: number;
  index: number;
  /** Another region is maximized: stay mounted but hidden (R-19). */
  hiddenByMax: boolean;
  maximized: boolean;
  onMax: () => void;
  onClose: () => void;
  onStep: (dir: -1 | 1) => void;
  onDragStart: () => void;
  onDrag: (dy: number) => void;
  /** Size of the region above, shown by the separator above this one. */
  aboveSize: number;
};

const X = (
  <svg width="12" height="12" viewBox="0 0 12 12" aria-hidden="true">
    <path d="M2.5 2.5l7 7M9.5 2.5l-7 7" stroke="currentColor" strokeWidth="1.5" strokeLinecap="round" />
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
const RESTORE = (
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

export function Region({
  view,
  ctx,
  size,
  index,
  hiddenByMax,
  maximized,
  onMax,
  onClose,
  onStep,
  onDragStart,
  onDrag,
  aboveSize,
}: Props) {
  const maxLabel = `${maximized ? "Restore" : "Maximize"} ${view.title}`;
  return (
    <div
      className="sp-region"
      data-region={view.id}
      hidden={hiddenByMax}
      style={{ flex: maximized ? "1 1 0" : `${size} 1 0` }}
    >
      {index > 0 && !maximized && (
        <Separator
          orientation="horizontal"
          label="Resize regions"
          now={aboveSize}
          min={SIZE_MIN}
          max={SIZE_MAX}
          onStep={onStep}
          onDragStart={onDragStart}
          onDrag={onDrag}
        />
      )}
      <div className="sp-rhead">
        <span className="sp-rtitle">{view.title}</span>
        <span className="sp-rsub">{view.subtitle?.(ctx)}</span>
        <button className="sp-ib" aria-label={maxLabel} title={maxLabel} onClick={onMax}>
          {maximized ? RESTORE : MAX}
        </button>
        <button className="sp-ib" aria-label={`Close ${view.title}`} title="Close" onClick={onClose}>
          {X}
        </button>
      </div>
      <div className="sp-rbody">
        <PanelBoundary>{view.render({ ...ctx, maximized })}</PanelBoundary>
      </div>
    </div>
  );
}
