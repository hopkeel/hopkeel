import { useRef, useState, type KeyboardEvent, type PointerEvent } from "react";
import { BAR_DEFAULT, BAR_MAX, BAR_MIN, clampBar, setSetting, useSettings } from "../state/tabs";

/** The left bar's edge: drag (pointer capture; saved on release), arrows ±10 px, Home / End, double-click or Enter
 * resets. `width` is what to draw now (the live drag, else the saved width). */
export function useBarResize() {
  const saved = useSettings((s) => s.barWidth);
  const [live, setLive] = useState<number | null>(null);
  const start = useRef<{ x: number; w: number } | null>(null);
  const save = (w: number) => setSetting({ barWidth: clampBar(w) });
  const width = live ?? saved;
  return {
    width,
    props: {
      role: "separator",
      "aria-orientation": "vertical",
      "aria-label": "Resize tabs",
      "aria-valuenow": width,
      "aria-valuemin": BAR_MIN,
      "aria-valuemax": BAR_MAX,
      tabIndex: 0,
      title: "Drag to resize, double-click to reset",
      onPointerDown: (e: PointerEvent<HTMLElement>) => {
        e.preventDefault();
        e.currentTarget.setPointerCapture?.(e.pointerId);
        start.current = { x: e.clientX, w: saved };
      },
      onPointerMove: (e: PointerEvent<HTMLElement>) => {
        if (start.current) setLive(clampBar(start.current.w + e.clientX - start.current.x));
      },
      onPointerUp: (e: PointerEvent<HTMLElement>) => {
        if (!start.current) return;
        save(start.current.w + e.clientX - start.current.x);
        start.current = null;
        setLive(null);
      },
      // A cancelled drag (the system took the pointer) leaves the width as it was.
      onPointerCancel: () => {
        start.current = null;
        setLive(null);
      },
      onDoubleClick: () => save(BAR_DEFAULT),
      onKeyDown: (e: KeyboardEvent<HTMLElement>) => {
        const to = {
          ArrowLeft: saved - 10,
          ArrowRight: saved + 10,
          Home: BAR_MIN,
          End: BAR_MAX,
          Enter: BAR_DEFAULT,
        }[e.key];
        if (to === undefined) return;
        e.preventDefault();
        save(to);
      },
    },
  } as const;
}
