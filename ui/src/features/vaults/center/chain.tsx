import { useState } from "react";

/** Which way a pointed-at button reaches along the chain: "up" (Send/Accept up to here: this row and every one above)
 * or "down" (Discard: this row and every one after it, since later changes build on it). */
type Reach = { i: number; dir: "up" | "down" } | null;

/** The rows a hovered or focused button would take, for the dots, the line and the button's own label. */
export function useReach() {
  const [reach, setReach] = useState<Reach>(null);
  const lit = (i: number) => !!reach && (reach.dir === "up" ? i <= reach.i : i >= reach.i);
  const on = (i: number, dir: "up" | "down") => reach?.i === i && reach.dir === dir;
  /** Row `i`'s halves of the line: lit only between two lit dots, so the fill stops at the target (review M9). */
  const line = (i: number) => ({ up: lit(i) && lit(i - 1), down: lit(i) && lit(i + 1) });
  const handlers = (i: number, dir: "up" | "down") => {
    const enter = () => setReach({ i, dir });
    const leave = () => setReach(null);
    return { onMouseEnter: enter, onMouseLeave: leave, onFocus: enter, onBlur: leave };
  };
  return { lit, on, line, handlers };
}

/** A row's numbered dot on the line that joins the chain (owner: "I like the line + number design"); the row's
 * `data-lit` fills it. */
export function Rail({
  n,
  first,
  last,
  line,
}: Readonly<{ n: number; first: boolean; last: boolean; line: { up: boolean; down: boolean } }>) {
  return (
    <span className="sc-rail" data-first={first || undefined} data-last={last || undefined} aria-hidden="true">
      {!first && <i data-half="up" data-on={line.up || undefined} />}
      {!last && <i data-half="down" data-on={line.down || undefined} />}
      <em>{n}</em>
    </span>
  );
}

/** "Send" on the first row, "Send up to here" below it, "Send these N" while pointed at. */
export const reachLabel = (verb: string, i: number, pointed: boolean) =>
  i === 0 ? verb : pointed ? `${verb} these ${i + 1}` : `${verb} up to here`;
