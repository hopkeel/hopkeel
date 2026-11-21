import { create } from "zustand";
import { commands, type ChangeDto } from "../../../bindings";
import { copyText } from "../../../app/clipboard";
import type { MenuItem } from "../../../app/ItemMenu";
import { errText } from "../../../state/hosts";

/** Bumped after an action here: the list and an open diff reload. A round's new state reloads them too. */
export const useChangesRev = create<{ rev: number; busy: string | null; err: string | null }>(() => ({
  rev: 0,
  busy: null,
  err: null,
}));

export type Act = "ignore" | "accept" | "endorse";

/** Runs one action on change `c` of vault `vaultId`; one at a time, its error kept for the page to show. */
export async function act(vaultId: string, c: ChangeDto, a: Act): Promise<void> {
  if (useChangesRev.getState().busy) return;
  useChangesRev.setState({ busy: c.id, err: null });
  try {
    if (a === "ignore") await commands.keepIgnoring(vaultId, c.id);
    else if (a === "accept") await commands.acceptChange(vaultId, c.id);
    else await commands.endorseChange(vaultId, c.id);
  } catch (e) {
    useChangesRev.setState({ err: errText(e) });
  } finally {
    useChangesRev.setState((s) => ({ rev: s.rev + 1, busy: null }));
  }
}

/** The card's actions in the card's order (M3-R17): Keep ignoring, Accept for me only, Endorse for the team. A
 * verified change has none; an accepted one can still be endorsed. */
export const actionsOf = (c: ChangeDto): Act[] =>
  c.kind === "unverified" ? ["ignore", "accept", "endorse"] : c.kind === "accepted" ? ["endorse"] : [];

export const ACT_LABEL: Record<Act, string> = {
  ignore: "Keep ignoring",
  accept: "Accept for me only",
  endorse: "Endorse for the team",
};

/** The ⋯ and right-click menu: View diff, Copy commit id, then the card's actions in its order. */
export function menuOf(vaultId: string, c: ChangeDto, view: () => void): MenuItem[] {
  return [
    { id: "view", label: "View diff", onClick: view },
    { id: "copy", label: "Copy commit id", onClick: () => void copyText(c.id).catch(() => {}) },
    ...actionsOf(c).map((a, i) => ({
      id: a,
      label: ACT_LABEL[a],
      sep: i === 0,
      disabled: a === "endorse" && !c.can_endorse ? (c.endorse_reason ?? "You can't endorse this change") : undefined,
      onClick: () => void act(vaultId, c, a),
    })),
  ];
}

/** "18:02" today, "Nov 20 18:02" before. */
export function when(secs: number): string {
  const d = new Date(secs * 1000);
  const t = d.toLocaleTimeString(undefined, { hour: "2-digit", minute: "2-digit" });
  return d.toDateString() === new Date().toDateString()
    ? t
    : `${d.toLocaleDateString(undefined, { month: "short", day: "numeric" })} ${t}`;
}

export const TAG: Record<ChangeDto["kind"], string> = {
  unverified: "Unverified",
  verified: "Verified",
  accepted: "Accepted for you",
};
