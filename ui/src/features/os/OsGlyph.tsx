// OS identification: the official mark (marks.ts) as one filled path in currentColor, else Hopkeel's own drawing
// (window for Windows, router, unknown): 24-unit grid, 1.6 stroke in currentColor.
import type { CSSProperties, ReactNode } from "react";
import type { Status } from "../../app/tabInfo";
import type { Glyph, Shape } from "./osGlyph";
import { MARKS } from "./marks";
import "./os.css";

const SHAPES: Readonly<Record<Exclude<Shape, "mark">, ReactNode>> = {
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
  desktop: (
    <>
      <rect x="3" y="4" width="18" height="12.5" rx="2" />
      <path d="M9 20h6M12 16.5V20" />
    </>
  ),
  unknown: (
    <>
      <circle cx="12" cy="12" r="8.5" strokeDasharray="3 2.6" />
      <path d="M9.8 9.6a2.3 2.3 0 1 1 3.2 2.1c-.7.3-1 .8-1 1.6M12 16.4v.1" />
    </>
  ),
};

/** The bare drawing, hidden from assistive tech: the label lives on the parent. 16px in tabs and rows, 24 in the rail. */
export function OsGlyph({ glyph, size = 16 }: { glyph: Glyph; size?: 16 | 24 }) {
  const common = { width: size, height: size, viewBox: "0 0 24 24", "aria-hidden": true } as const;
  if (glyph.mark)
    return (
      <svg {...common} fill="currentColor">
        <path d={MARKS[glyph.mark].path} />
      </svg>
    );
  return (
    <svg {...common} fill="none" stroke="currentColor" strokeWidth="1.6" strokeLinecap="round" strokeLinejoin="round">
      {glyph.shape !== "mark" && SHAPES[glyph.shape]}
    </svg>
  );
}

/** A labelled glyph; `state` adds the connection state as a corner badge in the A-07 dot shapes. */
export function OsMark({
  glyph,
  label,
  state,
  colour,
}: {
  glyph: Glyph;
  label: string;
  state?: Status;
  /** The session's vault colour (session tabs); the badge keeps its own state colour. */
  colour?: string;
}) {
  return (
    <span
      className={colour ? "osg vault-ink" : "osg"}
      role="img"
      aria-label={label}
      // why: a custom property; CSSProperties has no index for it. `.vault-ink` reads it (tabbar.css).
      style={colour ? ({ "--vault": colour } as CSSProperties) : undefined}
    >
      <OsGlyph glyph={glyph} />
      {state && <span className="dot" data-state={state} />}
    </span>
  );
}
