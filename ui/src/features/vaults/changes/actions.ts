import { create } from "zustand";
import { commands, type ChangeDto } from "../../../bindings";
import { copyText } from "../../../app/clipboard";
import type { MenuItem } from "../../../app/ItemMenu";
import { errText } from "../../../state/hosts";

/** Bumped after an action here: the list and an open diff reload. A round's new state reloads them too. `status` is
 * the last action's outcome, announced in the page's status region (A-05), and `err` its failure; both belong to
 * `vault`, so another vault's Changes page never shows them. */
export const useChangesRev = create<{
  rev: number;
  busy: string | null;
  vault: string | null;
  err: string | null;
  status: string | null;
}>(() => ({ rev: 0, busy: null, vault: null, err: null, status: null }));

/** The last action's error and outcome when they belong to `vaultId`. */
export const useOutcome = (vaultId: string) => {
  const mine = useChangesRev((s) => s.vault === vaultId);
  const err = useChangesRev((s) => s.err);
  const status = useChangesRev((s) => s.status);
  return mine ? { err, status } : { err: null, status: null };
};

export type Act = "ignore" | "accept" | "endorse";

const DONE: Record<Act, (c: ChangeDto, result: string | null) => string> = {
  ignore: (c) => `${c.short} is hidden until a newer change arrives.`,
  accept: (c) => `${c.short} is accepted for you only. Nothing is saved to the vault or sent.`,
  endorse: (c, e) => `${c.short} is endorsed${e ? ` (${e})` : ""}. It reaches the team at the next sync.`,
};

/** Runs one action on change `c` of vault `vaultId`; one at a time. Its outcome (with the endorse's short id, from the backend) or error is
 * kept for the page to announce. Resolves true when it went through. */
export async function act(vaultId: string, c: ChangeDto, a: Act): Promise<boolean> {
  if (useChangesRev.getState().busy) return false;
  useChangesRev.setState({ busy: c.id, vault: vaultId, err: null, status: null });
  try {
    let result: string | null = null;
    if (a === "ignore") await commands.keepIgnoring(vaultId, c.id);
    else if (a === "accept") await commands.acceptChange(vaultId, c.id);
    else result = await commands.endorseChange(vaultId, c.id);
    useChangesRev.setState({ status: DONE[a](c, result) });
    return true;
  } catch (e) {
    useChangesRev.setState({ err: errText(e) });
    return false;
  } finally {
    useChangesRev.setState((s) => ({ rev: s.rev + 1, busy: null }));
  }
}

/** The card's actions in the card's order (M3-R17): Keep ignoring, Accept for me only, Endorse for the team. A change
 * too large for a vault can only be ignored; an accepted one can still be endorsed; a verified or already endorsed one
 * has none. */
export const actionsOf = (c: ChangeDto): Act[] =>
  c.too_large
    ? ["ignore"]
    : c.kind === "unverified"
      ? ["ignore", "accept", "endorse"]
      : c.kind === "accepted"
        ? ["endorse"]
        : [];

export const ACT_LABEL: Record<Act, string> = {
  ignore: "Keep ignoring",
  accept: "Accept for me only",
  endorse: "Endorse for the team",
};

/** Why an action is greyed (P88), or null when it can run. */
export const blockedWhy = (c: ChangeDto, a: Act): string | null =>
  a === "endorse" && !c.can_endorse
    ? (c.endorse_reason ?? "You can't endorse this change")
    : a === "accept" && c.accept_reason
      ? c.accept_reason
      : null;

/** The ⋯ and right-click menu: View diff, Copy commit id, then the card's actions in its order. */
export function menuOf(vaultId: string, c: ChangeDto, view: () => void, acted: (a: Act) => void): MenuItem[] {
  return [
    { id: "view", label: "View diff", onClick: view },
    { id: "copy", label: "Copy change id", onClick: () => void copyText(c.id).catch(() => {}) },
    ...actionsOf(c).map((a, i) => ({
      id: a,
      label: ACT_LABEL[a],
      sep: i === 0,
      disabled: blockedWhy(c, a) ?? undefined,
      onClick: () => void act(vaultId, c, a).then((ok) => ok && acted(a)),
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
  endorsed: "Endorsed",
};
