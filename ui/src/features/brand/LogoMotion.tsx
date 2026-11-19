import { useState, type ReactNode } from "react";
import { useReducedMotion } from "../../theme/reducedMotion";
import { LOGO_PATH, LOGO_POINTS, LINE_LENGTH, logoFrames, svgList, type LogoFrames, type Mode } from "./logoMotion";
import "./brand.css";

const FRAMES: Record<Mode, LogoFrames> = { launch: logoFrames("launch"), working: logoFrames("working") };

/** The finished mark: the line through three dots, the middle one hollow. */
function FinishedMark() {
  return (
    <>
      <path className="lm-line" d={LOGO_PATH} />
      {LOGO_POINTS.map(([cx, cy], i) => (
        <circle key={i} className={i === 1 ? "lm-dot lm-mid" : "lm-dot"} cx={cx} cy={cy} r="10" />
      ))}
      <circle className="lm-hole" cx={LOGO_POINTS[1]?.[0]} cy={LOGO_POINTS[1]?.[1]} r="8" />
    </>
  );
}

/** One cycle of the motion as SMIL `<animate>` values: the browser plays it, with no script per frame. */
function Moving({ f }: { f: LogoFrames }) {
  const keyTimes = svgList(f.keyTimes, 4);
  const timing = { keyTimes, dur: `${f.dur}s`, ...(f.loop ? { repeatCount: "indefinite" } : { fill: "freeze" }) };
  const anim = (attr: string, xs: readonly number[], digits: number): ReactNode => (
    <animate attributeName={attr} values={svgList(xs, digits)} {...timing} />
  );
  const mid = f.big[1];
  return (
    <>
      <path
        className="lm-line"
        d={LOGO_PATH}
        strokeDasharray={LINE_LENGTH}
        strokeDashoffset={f.line.dashoffset[0]}
        opacity={f.line.opacity[0]}
      >
        {anim("stroke-dashoffset", f.line.dashoffset, 1)}
        {anim("opacity", f.line.opacity, 2)}
      </path>
      {f.small.map((s, j) => (
        <circle key={`s${j}`} className="lm-dot" cx={s.cx[0]} cy={s.cy[0]} r={s.r[0]} opacity={s.opacity[0]}>
          {anim("cx", s.cx, 1)}
          {anim("cy", s.cy, 1)}
          {anim("opacity", s.opacity, 2)}
          {anim("r", s.r, 2)}
        </circle>
      ))}
      {f.big.map((b, i) => (
        <circle key={`b${i}`} className={i === 1 ? "lm-dot lm-mid" : "lm-dot"} cx={b.cx[0]} cy={b.cy[0]} r="10">
          {anim("cx", b.cx, 1)}
          {anim("cy", b.cy, 1)}
        </circle>
      ))}
      {mid && (
        // The hollow centre of the middle dot (its fill, under the stroke). SMIL animates only numbers here; the
        // colours come from CSS tokens. Launch hollows it as the line finishes; working keeps it hollow.
        <circle className="lm-hole" cx={mid.cx[0]} cy={mid.cy[0]} r="8" opacity={f.hollowAt === null ? 1 : 0}>
          {anim("cx", mid.cx, 1)}
          {anim("cy", mid.cy, 1)}
          {f.hollowAt !== null && (
            <animate attributeName="opacity" from="0" to="1" begin={`${f.hollowAt}s`} dur="0.25s" fill="freeze" />
          )}
        </circle>
      )}
    </>
  );
}

/**
 * The animated logo. `launch` plays once (4.5 s) then holds the finished mark; `working` loops (6 s). Under reduced
 * motion it is the finished mark with a soft opacity pulse. Never used on the terminal canvas.
 */
export function LogoMotion({ mode, size = 96, label }: { mode: Mode; size?: number; label?: string }) {
  const reduced = useReducedMotion();
  // Launch plays once per mount: coming back from working holds the finished mark instead of replaying it.
  const [prev, setPrev] = useState(mode);
  const [launched, setLaunched] = useState(false);
  if (prev !== mode) {
    setPrev(mode);
    if (prev === "launch") setLaunched(true);
  }
  const still = reduced || (mode === "launch" && launched);
  const a11y = label ? { role: "img", "aria-label": label } : { "aria-hidden": true };
  return (
    <svg
      // A new <svg> starts a new SMIL timeline: begin times count from its insertion.
      key={still ? "still" : mode}
      className={reduced ? "lm lm-rm" : "lm"}
      data-mode={still ? "still" : mode}
      width={size}
      height={size}
      viewBox="0 0 200 200"
      {...a11y}
    >
      {still ? <FinishedMark /> : <Moving f={FRAMES[mode]} />}
    </svg>
  );
}
