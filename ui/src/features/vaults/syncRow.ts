import type { VaultSummaryDto } from "../../bindings";

/** The shape of a row's status mark (A-07: always beside its text). */
export type Dot = "ok" | "sync" | "off" | "behind" | "fail" | "loc" | "paused";
export type LoudButton = {
  id: "review" | "refused" | "resolve" | "whatnow" | "details" | "discard" | "signin" | "token" | "backup";
  label: string;
};
/** A footer row: quiet (one line of shape + text) or loud (a status box with its buttons, M3SyncStatus / M3SyncStates). */
export type Row =
  | { kind: "quiet"; dot: Dot; label: string; detail?: string }
  | {
      kind: "loud";
      tone: "warn" | "danger";
      title: string;
      detail: string;
      buttons: LoudButton[];
    };

/** A conflicted file as the footer names it: "hosts/prod/db-1.toml" → "db-1". */
const fileName = (path: string) => (path.split("/").pop() ?? path).replace(/\.toml$/, "");
const plural = (n: number, w: string) => `${n} ${w}${n === 1 ? "" : "s"}`;
/** "2 min ago", from unix seconds. */
export function agoText(at: number, now: number): string {
  const m = Math.floor((now - at * 1000) / 60_000);
  return m < 1 ? "just now" : m < 60 ? `${m} min ago` : `${Math.floor(m / 60)} h ago`;
}

/** What the footer shows for `v`: a running Sync now first, then the loud states, then a sign-in (owner R2: a loud
 * state wins over it), then the quiet ones. `lastAt` (unix seconds) is the last round's time. */
export function footerRow(v: VaultSummaryDto, o: { running?: boolean; lastAt?: number; now: number }): Row {
  const { state: s, attention: a } = v;
  if (o.running)
    return {
      kind: "quiet",
      dot: "sync",
      label: "Syncing…",
      detail: "get, verify, send",
    };
  switch (s.type) {
    case "WaitingForReview":
      return {
        kind: "loud",
        tone: "warn",
        title: plural(s.unverified, "unverified change"),
        detail: "Still using the trusted version",
        buttons: [{ id: "review", label: "Review" }],
      };
    case "ChangesRefused":
      return {
        kind: "loud",
        tone: "warn",
        title: plural(s.refused, "change") + " refused",
        detail: "Nothing in your vault changed",
        buttons: [{ id: "refused", label: "Show" }],
      };
    case "Conflicts":
      return {
        kind: "loud",
        tone: "danger",
        title: plural(s.paths.length, "conflict"),
        detail: `${s.paths.length === 1 ? fileName(s.paths[0] ?? "it") : `${s.paths.length} files`} wait${s.paths.length === 1 ? "s" : ""}; the rest synced`,
        buttons: [{ id: "resolve", label: "Resolve…" }],
      };
    case "HistoryRewritten":
      return {
        kind: "loud",
        tone: "danger",
        title: "The repository's history was rewritten",
        detail: "Nothing was applied or sent",
        buttons: [{ id: "whatnow", label: "What now?" }],
      };
    case "LocalChangesRefused":
      return {
        kind: "loud",
        tone: "warn",
        title: `${s.count} of your changes weren't accepted`,
        detail: s.reason,
        buttons: [
          { id: "details", label: "Details" },
          { id: "discard", label: "Discard…" },
        ],
      };
    default:
  }
  // https through the credential helper: background rounds can't use it (owner R2), so it reads as sign-in. Sync now
  // runs the helper (the user started it); a token makes background rounds work.
  if (v.helper_sign_in && s.type !== "PushFailed")
    return {
      kind: "loud",
      tone: "warn",
      title: "Sign in to sync",
      detail: "Background sync can't use your git credential helper",
      buttons: [
        { id: "signin", label: "Sync now" },
        { id: "token", label: "Add a token…" },
      ],
    };
  if (a?.type === "SignIn" && s.type !== "PushFailed")
    return {
      kind: "loud",
      tone: "warn",
      title: "Sign in to sync",
      detail: "Hopkeel needs your answer to reach the repository",
      buttons: [{ id: "signin", label: "Sync now" }],
    };
  if (a?.type === "Error")
    return {
      kind: "quiet",
      dot: "fail",
      label: "Sync failed",
      detail: a.message,
    };
  switch (s.type) {
    case "UpToDate":
      return {
        kind: "quiet",
        dot: "ok",
        label: "Up to date",
        ...(o.lastAt ? { detail: agoText(o.lastAt, o.now) } : {}),
      };
    case "Offline":
      return {
        kind: "quiet",
        dot: "off",
        label: "Offline",
        detail: `${s.queued} queued`,
      };
    case "Behind":
      return {
        kind: "quiet",
        dot: "behind",
        label: `${s.incoming} incoming`,
        detail: "next sync",
      };
    case "PushFailed":
      return {
        kind: "quiet",
        dot: "fail",
        label: "Sending failed",
        detail: s.reason,
      };
    case "LocalOnly":
      // The personal vault with no remote has no copy anywhere else (owner, 2026-12-06).
      if (v.role === "owner")
        return {
          kind: "loud",
          tone: "warn",
          title: "Only on this computer",
          detail: "Lose this computer and the vault is gone",
          buttons: [{ id: "backup", label: "Back up…" }],
        };
      return { kind: "quiet", dot: "loc", label: "Local only" };
    case "Paused":
      return {
        kind: "quiet",
        dot: "paused",
        label: "Paused",
        detail: "edits wait on this computer",
      };
    case "NotSynced":
      return { kind: "quiet", dot: "off", label: "Not synced yet" };
    default:
      // The loud states returned above.
      return { kind: "quiet", dot: "off", label: "Not synced yet" };
  }
}
