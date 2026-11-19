import { useRef, type KeyboardEvent, type PointerEvent } from "react";

type Props = {
  orientation: "vertical" | "horizontal";
  label: string;
  now: number;
  min: number;
  max: number;
  hidden?: boolean;
  /** Arrow key: -1 moves the separator left/up, 1 right/down. */
  onStep: (dir: -1 | 1) => void;
  /** Called when a drag starts, so the owner can note its base value. */
  onDragStart?: () => void;
  /** Pointer travel since the drag began, in px (x for vertical, y for horizontal). */
  onDrag: (delta: number) => void;
  /** Called when a drag ends. */
  onDragEnd?: () => void;
};

/** A focusable, draggable splitter. */
export function Separator({
  orientation,
  label,
  now,
  min,
  max,
  hidden,
  onStep,
  onDragStart,
  onDrag,
  onDragEnd,
}: Props) {
  const start = useRef<number | null>(null);
  const vertical = orientation === "vertical";
  const coord = (e: PointerEvent) => (vertical ? e.clientX : e.clientY);
  // Up, cancel and lost capture all end a drag; only the first one persists it.
  const end = () => {
    if (start.current === null) return;
    start.current = null;
    onDragEnd?.();
  };
  const keys = vertical ? ["ArrowLeft", "ArrowRight"] : ["ArrowUp", "ArrowDown"];
  const onKeyDown = (e: KeyboardEvent) => {
    const i = keys.indexOf(e.key);
    if (i < 0) return;
    e.preventDefault();
    onStep(i === 0 ? -1 : 1);
  };
  return (
    <div
      className={vertical ? "sp-vdiv" : "sp-hdiv"}
      role="separator"
      aria-orientation={orientation}
      aria-label={label}
      aria-valuenow={Math.round(now)}
      aria-valuemin={min}
      aria-valuemax={max}
      tabIndex={0}
      hidden={hidden}
      onKeyDown={onKeyDown}
      onPointerDown={(e) => {
        e.preventDefault();
        start.current = coord(e);
        e.currentTarget.setPointerCapture?.(e.pointerId);
        onDragStart?.();
      }}
      onPointerMove={(e) => {
        if (start.current !== null) onDrag(coord(e) - start.current);
      }}
      onPointerUp={end}
      onPointerCancel={end}
      onLostPointerCapture={end}
    />
  );
}
