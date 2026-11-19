import { getCurrentWebview } from "@tauri-apps/api/webview";
import { useEffect, useRef, type RefObject } from "react";
import { OS_FILE_DROP } from "../../app/platform";

/** Calls `onDrop` with the paths of OS files dropped inside `zone` (Tauri's drag-drop event; Linux only, P22).
 * A drop anywhere else, or on a hidden tab's view, is ignored: the point must hit the zone's visible element. */
export function useOsDrop(zone: RefObject<HTMLElement | null>, onDrop: (paths: string[]) => void) {
  const latest = useRef(onDrop);
  useEffect(() => void (latest.current = onDrop));
  useEffect(() => {
    if (!OS_FILE_DROP) return;
    let live = true;
    let un: (() => void) | null = null;
    getCurrentWebview()
      .onDragDropEvent(({ payload: p }) => {
        if (p.type !== "drop" || !Array.isArray(p.paths)) return;
        // Positions are physical pixels; the DOM is in CSS pixels.
        const r = window.devicePixelRatio || 1;
        const hit = document.elementFromPoint(p.position.x / r, p.position.y / r);
        const paths = p.paths.filter((x): x is string => typeof x === "string");
        if (hit && zone.current?.contains(hit) && paths.length) latest.current(paths);
      })
      .then(
        (f) => (live ? (un = f) : f()),
        () => {}, // no webview events (tests, harness): Upload still works
      );
    return () => {
      live = false;
      un?.();
    };
  }, [zone]);
}
