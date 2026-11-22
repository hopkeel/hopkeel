import type { KeyboardEvent } from "react";
import { useUi } from "../../state/ui";
import { vaultInk } from "../vaults/colours";
import { inView, isPickKey, tabDrag, togglePick, useSplit } from "./split";

/** A session tab's or row's part in splitting the screen. */
export type SplitFace = { picked: number; lit: boolean };
/** Its pick number (0: not picked) and whether it is a pane of the view on screen. */
export function useSplitFace(tab: string): SplitFace {
  const picked = useSplit((s) => s.picked.indexOf(tab) + 1);
  const active = useUi((u) => u.active);
  const lit = useSplit((s) => inView(s.tree, active) && inView(s.tree, tab));
  return { picked, lit };
}

/** A session tab's or row's keys and drag: Ctrl/⌘+Space picks (its keyup must not click the tab), and it drags onto
 * the view's panes. */
export const pickHandlers = (tab: string) => ({
  ...tabDrag(tab),
  onKeyDown: (e: KeyboardEvent) => {
    if (!isPickKey(e)) return;
    e.preventDefault();
    togglePick(tab);
  },
  onKeyUp: (e: KeyboardEvent) => {
    if (isPickKey(e)) e.preventDefault();
  },
});

/** The pick number, on a fill in the session's vault colour (the name carries it in words). */
export const PickNum = ({ n, colour }: { n: number; colour: string }) => (
  <span className="pick-num" style={vaultInk(colour)} aria-hidden="true">
    {n}
  </span>
);
