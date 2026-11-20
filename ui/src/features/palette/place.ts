type Box = { readonly left: number; readonly top: number; readonly width: number; readonly height: number };

/** The palette's width at most, the gap under the pill, and the room kept from the window edges (board M2PaletteMotion). */
const WIDTH = 560;
const GAP = 6;
const EDGE = 16;

/**
 * Where the palette rests: centred on the title-bar pill, 6 px under it, 16 px clear of the window edges, all on whole
 * pixels (no transform at rest, P92). `grow` is the pill's rect relative to that place, which the open animation starts
 * from and the close returns to; null under reduced motion (a fade only). Null when there is no laid-out pill.
 */
export function placePalette(pill: Box | null, windowWidth: number, reduced: boolean) {
  if (!pill || pill.width === 0) return null;
  const width = Math.min(WIDTH, windowWidth - 2 * EDGE);
  const centred = Math.round(pill.left + pill.width / 2 - width / 2);
  const left = Math.max(EDGE, Math.min(centred, windowWidth - EDGE - width));
  const top = Math.round(pill.top + pill.height) + GAP;
  const grow = reduced
    ? null
    : {
        dx: Math.round(pill.left) - left,
        dy: Math.round(pill.top) - top,
        w: Math.round(pill.width),
        h: Math.round(pill.height),
      };
  return { left, top, width, grow };
}
