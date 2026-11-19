import { useRef, type CSSProperties, type RefObject } from "react";
import { Separator } from "../sidepane/Separator";
import { setPaneRatio, type SplitBox } from "./panes";

/** Arrow keys move a splitter by 5 % of its split. */
const STEP = 0.05;
const pct = (n: number) => `${n * 100}%`;

/** The house separator (6 px, keyboard-resizable) between a split's two panes, mapping px to the split's ratio. */
export function Splitter({ tabId, box, area }: { tabId: string; box: SplitBox; area: RefObject<HTMLDivElement> }) {
  const base = useRef({ ratio: box.ratio, px: 1 });
  const row = box.dir === "row";
  // Centred on the boundary between the two panes.
  const at = row ? box.x + box.w * box.ratio : box.y + box.h * box.ratio;
  const style: CSSProperties = row
    ? { left: `calc(${pct(at)} - 3px)`, top: pct(box.y), height: pct(box.h) }
    : { top: `calc(${pct(at)} - 3px)`, left: pct(box.x), width: pct(box.w) };
  return (
    <div className="pane-split" data-dir={box.dir} style={style}>
      <Separator
        orientation={row ? "vertical" : "horizontal"}
        label="Resize panes"
        now={box.ratio * 100}
        min={15}
        max={85}
        onStep={(dir) => setPaneRatio(tabId, box.path, box.ratio + dir * STEP)}
        onDragStart={() => {
          const r = area.current?.getBoundingClientRect();
          base.current = {
            ratio: box.ratio,
            px: Math.max(1, row ? (r?.width ?? 0) * box.w : (r?.height ?? 0) * box.h),
          };
        }}
        onDrag={(d) => setPaneRatio(tabId, box.path, base.current.ratio + d / base.current.px)}
      />
    </div>
  );
}
