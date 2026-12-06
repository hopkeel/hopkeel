import { useId } from "react";
import { OsGlyph } from "../os/OsGlyph";
import type { Glyph } from "../os/osShape";
import type { RouteNode } from "./route";

// The Connecting board's 900x300 stage: this device bottom-left, the destination top-right, hops evenly between.
const [X0, Y0, X1, Y1] = [120, 240, 840, 60];

const WORD = { connecting: "connecting", auth: "authenticating" } as const;

/**
 * The route, drawn from the session's hop list and driven by node state. One-shot changes (draw, fill, glow ring,
 * burst, shake) are CSS keyed on `data-state`, so they start when the state does; only endless loops (the pulse, the
 * authenticating orbit) are SMIL. Reduced motion draws the same states with neither.
 */
export function ConnectRoute({
  nodes,
  reduced,
  glyph,
  note,
  dropped,
}: {
  nodes: readonly RouteNode[];
  reduced: boolean;
  glyph: Glyph | null;
  /** An error line drawn under the failed hop (gave up: the last try's error). Already made safe to show. */
  note?: string;
  /** A live session that was lost: the failed hop is where it dropped, and the destination was reached once. */
  dropped?: boolean;
}) {
  // Tabs stay mounted: each route needs its own filter id.
  const glow = `co-glow-${useId().replace(/:/g, "")}`;
  const n = nodes.length;
  const pt = (k: number) => [X0 + (k * (X1 - X0)) / n, Y0 - (k * (Y0 - Y1)) / n] as const;
  const failedAt = nodes.findIndex((x) => x.state === "failed");
  const filter = reduced ? undefined : `url(#${glow})`;
  const [dx, dy] = pt(0);
  return (
    <svg
      className="co-route"
      viewBox="0 0 900 300"
      aria-hidden="true"
      data-reduced={reduced || undefined}
      data-failed={failedAt >= 0 || undefined}
      data-dropped={dropped || undefined}
    >
      <defs>
        <filter id={glow} x="-50%" y="-50%" width="200%" height="200%">
          <feGaussianBlur stdDeviation="4" result="b" />
          <feMerge>
            <feMergeNode in="b" />
            <feMergeNode in="SourceGraphic" />
          </feMerge>
        </filter>
      </defs>
      {nodes.map((node, i) => {
        const [x1, y1] = pt(i);
        const [x2, y2] = pt(i + 1);
        const line = { x1, y1, x2, y2 };
        return (
          // The hop index is the node's identity on a route.
          <g key={`link-${i}`} className="co-link" data-state={node.state}>
            <line className="co-base" {...line} strokeDasharray={failedAt >= 0 && i > failedAt ? "4 6" : undefined} />
            {/* SVG filters re-run on the CPU every frame of an animation (WebKitGTK): only the finished link glows. */}
            {filter && (node.state === "auth" || node.state === "up" || node.state === "failed") && (
              <line className="co-draw co-glowline" {...line} pathLength={1} filter={filter} />
            )}
            <line className="co-draw" {...line} pathLength={1} />
            {!reduced && node.state === "connecting" && (
              <circle className="co-pulse" r="4">
                <animateMotion path={`M${x1} ${y1} L${x2} ${y2}`} dur="1.2s" repeatCount="indefinite" />
              </circle>
            )}
          </g>
        );
      })}
      <circle className="co-device" cx={dx} cy={dy} r="9" filter={filter} />
      <text className="co-label co-label-device" x={dx} y={dy + 32} textAnchor="middle">
        this device
      </text>
      {nodes.map((node, i) => {
        const [x, y] = pt(i + 1);
        const dest = i === n - 1;
        const r = dest ? 11 : 9;
        const unreached = failedAt >= 0 && i > failedAt;
        let label = node.label;
        if (dest && unreached) label += dropped ? " · connection lost" : " · not reached";
        else if (reduced && (node.state === "connecting" || node.state === "auth")) label += ` · ${WORD[node.state]}`;
        return (
          <g key={`node-${i}`} className="co-node" data-state={node.state} data-dest={dest || undefined}>
            {node.state === "failed" ? (
              <g className="co-shake">
                <rect
                  className="co-diamond"
                  x={x - 8}
                  y={y - 8}
                  width="16"
                  height="16"
                  rx="2"
                  transform={`rotate(45 ${x} ${y})`}
                />
              </g>
            ) : (
              <circle className="co-dot" cx={x} cy={y} r={r} strokeDasharray={unreached ? "4 4" : undefined} />
            )}
            {!reduced && node.state === "auth" && (
              <circle className="co-orbit" cx={x} cy={y} r="16">
                <animateTransform
                  attributeName="transform"
                  type="rotate"
                  from={`0 ${x} ${y}`}
                  to={`360 ${x} ${y}`}
                  dur="1.2s"
                  repeatCount="indefinite"
                />
              </circle>
            )}
            {/* A dropped route redraws hops that were already up: no glow replay. */}
            {!reduced && node.state === "up" && !dropped && (
              <circle className={dest ? "co-burst" : "co-ring"} cx={x} cy={y} r={r} />
            )}
            {dest && glyph && node.state !== "failed" && (
              <g className="co-glyph" transform={`translate(${x - 8} ${y - 8})`}>
                <OsGlyph glyph={glyph} />
              </g>
            )}
            <text className="co-label" x={x} y={y + (dest ? 36 : 32)} textAnchor="middle">
              {label}
            </text>
            {note && node.state === "failed" && (
              <text className="co-note" x={x} y={y + (dest ? 54 : 50)} textAnchor="middle">
                {note}
              </text>
            )}
          </g>
        );
      })}
    </svg>
  );
}
