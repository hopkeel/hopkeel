// Hopline's own OS drawings: 24-unit grid, 1.6 stroke in currentColor, shown at 16px. Paths copied from the
// OsGlyphs board; the laptop (macOS) and router are not on the board and are drawn in the same grammar.
import type { ReactNode } from "react";
import type { Status } from "../../app/tabInfo";
import type { Glyph, Shape } from "./osGlyph";
import "./os.css";

const SHAPES: Readonly<Record<Shape, ReactNode>> = {
  circle: <circle cx="12" cy="12" r="9" />,
  square: <rect x="3.2" y="3.2" width="17.6" height="17.6" rx="4.5" />,
  triangle: <path d="M12 3 21 20H3z" />,
  capsule: <rect x="2.5" y="6" width="19" height="12" rx="6" />,
  diamond: <path d="M12 2.8 21.2 12 12 21.2 2.8 12z" />,
  hexagon: <path d="M12 2.8 20 7.4v9.2L12 21.2 4 16.6V7.4z" />,
  bsd: <path d="M12 3a9 9 0 1 0 0 18a9 9 0 1 0 0-18M12 7a5 5 0 1 0 0 10" />,
  laptop: (
    <>
      <rect x="5" y="5.5" width="14" height="10" rx="1.5" />
      <path d="M2.8 18.5h18.4" />
    </>
  ),
  window: (
    <>
      <rect x="3.5" y="4.5" width="17" height="15" rx="2" />
      <path d="M3.5 9h17M12 9v10.5" />
    </>
  ),
  router: (
    <>
      <rect x="3" y="12.5" width="18" height="7" rx="2" />
      <path d="M7 12.5 6 6M17 12.5l1-6.5M7.5 16h.01M11 16h.01" />
    </>
  ),
  unknown: (
    <>
      <circle cx="12" cy="12" r="8.5" strokeDasharray="3 2.6" />
      <path d="M9.8 9.6a2.3 2.3 0 1 1 3.2 2.1c-.7.3-1 .8-1 1.6M12 16.4v.1" />
    </>
  ),
};

/** The bare drawing, hidden from assistive tech: the label lives on the parent. */
export function OsGlyph({ glyph }: { glyph: Glyph }) {
  return (
    <svg
      width="16"
      height="16"
      viewBox="0 0 24 24"
      aria-hidden="true"
      fill="none"
      stroke="currentColor"
      strokeWidth="1.6"
      strokeLinecap="round"
      strokeLinejoin="round"
    >
      {SHAPES[glyph.shape]}
      {glyph.mono && (
        <text
          // The board sets the triangle's monogram 0.2 lower to sit inside its narrower top.
          x="12"
          y={glyph.shape === "triangle" ? 15.6 : 15.4}
          textAnchor="middle"
          fontFamily="Inter, sans-serif"
          // The board says 700, but Inter is only loaded up to 600, which is what renders (on the board too).
          fontWeight="600"
          fontSize={glyph.mono.length > 1 ? 7 : 8.6}
          fill="currentColor"
          stroke="none"
        >
          {glyph.mono}
        </text>
      )}
    </svg>
  );
}

/** A labelled glyph; `state` adds the connection state as a corner badge in the A-07 dot shapes. */
export function OsMark({ glyph, label, state }: { glyph: Glyph; label: string; state?: Status }) {
  return (
    <span className="osg" role="img" aria-label={label}>
      <OsGlyph glyph={glyph} />
      {state && <span className="dot" data-state={state} />}
    </span>
  );
}
