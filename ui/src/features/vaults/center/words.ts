import type { FailKindDto, SyncStateDto, VaultSummaryDto } from "../../../bindings";
import { when } from "../changes/actions";
import { serverName } from "../serverName";
import { agoText } from "../syncRow";
import { syncText } from "../syncText";
import { stateWords } from "../VaultMenu";
import { readOnlyWhy } from "../readOnly";

export const changes = (n: number) => `${n} ${n === 1 ? "change" : "changes"}`;

/** When a row was made: "4 min ago" within the hour, then "today 09:12", then "Nov 20 18:02". Nothing when the time
 * couldn't be read (never 1970). */
export function stamp(secs: number | null, now: number): string {
  if (!secs) return "";
  if (now - secs * 1000 < 3_600_000) return agoText(secs, now);
  const d = new Date(secs * 1000);
  return d.toDateString() === new Date(now).toDateString() ? `today ${when(secs)}` : when(secs);
}

/** Changes that came in and wait for the person: Keep ignoring's are left out (owner call, round 1). */
export const toReview = (v: VaultSummaryDto) => Math.max(0, v.unverified - (v.ignored ?? 0));

/** What waits for the person in `v`: changes to send and changes to review (the header badge adds these up). */
export const needs = (v: VaultSummaryDto) => v.ready_to_send + toReview(v);

/** The one action a vault needs on All vaults, or null when it is fine. "open": its page in the Sync center. */
export type VaultAct = { to: "open" | "resolve" | "settings"; label: string };
/** A push the server refused for who is asking (a token, a sign-in), not for what was sent. */
const AUTH = /sign[- ]?in|auth|denied|token|credential|permission|\b40[13]\b/i;
const pushAuth = (v: VaultSummaryDto) =>
  v.state.type === "PushFailed" && v.state.kind === "Other" && AUTH.test(v.state.reason);

/** What a recognised refusal means and what to do (board UsabilityRefused), with the account Hopkeel signs in as when
 * the server named it (`a`), else in words that don't guess; null for one the server words alone. A full Record, so a
 * new kind fails the type check until it is worded here. */
const REFUSED: Record<
  FailKindDto,
  { why: (a: string | null) => string; todo: (a: string | null) => string; fix: FixId } | null
> = {
  // Clears on its own: Hopkeel gets the new changes and sends again.
  Ahead: null,
  Protected: {
    why: (a) =>
      `The server only lets some accounts change main in this vault, and ${a ?? "the one Hopkeel signs in with"} isn't one of them.`,
    todo: (a) =>
      `Ask a maintainer of {repo} to let ${a ?? "that account"} push to main, or sign in with an account that can.`,
    fix: "settings",
  },
  NoWrite: {
    why: (a) => `${a ?? "The account Hopkeel signs in with"} can read this repository but not change it.`,
    todo: () => "Ask a maintainer to give it write access, or sign in with an account that can.",
    fix: "settings",
  },
  ForcePush: {
    why: () => "The server doesn't let anyone replace the history of main.",
    todo: (a) =>
      `Ask a maintainer to allow it for ${a ?? "this account"} just for this, or restore on a computer whose account may.`,
    fix: "sync",
  },
  PushRule: {
    why: () => "The server only takes changes made under certain emails, and Hopkeel's changes don't match.",
    todo: () => "Ask a maintainer to relax the rule for this repository.",
    fix: "sync",
  },
  TooLarge: {
    why: () => "One file in these changes is larger than the server allows{limit}.",
    todo: () => "Remove the large file from the vault, or ask a maintainer to raise the limit.",
    fix: "sync",
  },
  Other: null,
};

/** The SSH key a Keychain identity signs in with: its name and `SHA256:` fingerprint. */
export type SignInKey = { name: string; fingerprint?: string };

/** A fingerprint shortened as the board writes it: "SHA256:Rc7v…4LmT". */
export const shortFingerprint = (fp: string) => fp.replace(/^(SHA256:)(.{4}).{2,}(.{4})$/, "$1$2…$3");

/** The account the server named for this sign-in (R02): a token's, or what git's credential helper signed in as. */
export const accountOf = (v: VaultSummaryDto) =>
  v.sign_in?.type === "Token" || v.sign_in?.type === "CredentialHelper" ? (v.account ?? null) : null;

/** Who Hopkeel signed in as, by method (board UsabilityRefused, "Who signed in, by method"). A token's or the credential
 * helper's account is the server's who-am-I answer (R02); otherwise the server decides. Null without a remote. */
export function signedInAs(v: VaultSummaryDto, key?: SignInKey): string | null {
  const a = v.sign_in;
  if (!a) return null;
  const who = accountOf(v);
  switch (a.type) {
    case "Token":
      return who
        ? `Hopkeel signed in as ${who} with an access token.`
        : "Hopkeel signed in with an access token; the server decides which account that token belongs to.";
    case "Identity": {
      const fp = key?.fingerprint ? ` (${shortFingerprint(key.fingerprint)})` : "";
      return `Hopkeel signed in with the SSH key ${key ? `${key.name}${fp}` : "from the Keychain"}; the server decides which account that key belongs to.`;
    }
    case "Agent":
      return "Hopkeel signed in with the keys your SSH agent offers; the server decides which account they belong to.";
    case "CredentialHelper":
      return who
        ? `Hopkeel signed in as ${who} through git's credential helper on this computer.`
        : "Hopkeel signed in through git's credential helper on this computer; the server decides which account that is.";
  }
}

export function actionOf(v: VaultSummaryDto): VaultAct | null {
  const s = v.state.type;
  if (s === "Conflicts") return { to: "resolve", label: "Resolve…" };
  if (pushAuth(v) || v.helper_sign_in) return { to: "settings", label: "Open vault settings…" };
  if (s === "HistoryRewritten" || s === "LocalChangesRefused" || s === "PushFailed" || toReview(v) > 0)
    return { to: "open", label: "Review" };
  if (v.attention?.type === "SignIn") return { to: "open", label: "Review" };
  if (s === "ChangesRefused" || v.refused?.changes.length) return { to: "open", label: "Show" };
  if (v.ready_to_send > 0) return { to: "open", label: "Review and send" };
  return null;
}

/** A vault's state in a word or two (the vault menu's words, with review counted). */
export const stateWord = (v: VaultSummaryDto) =>
  toReview(v) > 0 && (v.state.type === "WaitingForReview" || v.ready_to_send === 0)
    ? `${toReview(v)} came in for review`
    : stateWords(v);

export type FixId = "sync" | "settings" | "resume" | "resolve" | "discard" | "overview";
/** When sync can't finish: what happened, what is safe, the one fix, and details (owner board "When sync can't
 * finish"). Null while sync works. */
export type Problem = {
  title: string;
  safe: string;
  fix: { id: FixId; label: string } | null;
  details?: string;
  /** What the server said, shown in full with Copy and Sync now (board UsabilityRefused). */
  said?: string;
};

/** A repository's address for people: no scheme, no sign-in, no ".git" ("git.example.com/team/vault"). */
const repoLabel = (a: string | null) =>
  a
    ?.trim()
    .replace(/^[a-z][a-z+.-]*:\/\//i, "")
    .replace(/^[^@/]+@/, "")
    .replace(/^([^/:]+):(?!\d+(\/|$))/, "$1/")
    .replace(/\.git$/, "") || "the repository";

const sentence = (s: string) => {
  const t = s.trim();
  return `${t.charAt(0).toUpperCase()}${t.slice(1)}${/[.!?]$/.test(t) ? "" : "."}`;
};

export function problemOf(v: VaultSummaryDto, key?: SignInKey): Problem | null {
  const server = serverName(v.remote);
  const n = v.ready_to_send;
  const kept = (until: string) =>
    n > 0
      ? `Your ${changes(n)} ${n === 1 ? "is" : "are"} safe on this device and go out ${until}.`
      : "Nothing is lost.";
  const s = v.state;
  switch (s.type) {
    case "Conflicts":
      return {
        title: `${s.paths.length} ${s.paths.length === 1 ? "conflict" : "conflicts"} to resolve.`,
        safe: "The rest synced. Your changes are safe on this device.",
        fix: { id: "resolve", label: "Resolve…" },
      };
    case "HistoryRewritten":
      return {
        title: `Someone replaced the vault's history on ${server}.`,
        safe: "Hopkeel keeps using the version you trust and sends nothing until this is settled.",
        fix: { id: "overview", label: "What now?" },
      };
    case "LocalChangesRefused":
      return {
        title: `${s.count} of your changes ${s.count === 1 ? "wasn't" : "weren't"} accepted.`,
        safe: "Discard them to continue. A recovery copy stays on this computer.",
        fix: { id: "discard", label: "Discard…" },
        details: s.reason,
      };
    case "PushFailed": {
      const r = REFUSED[s.kind];
      const took = `The repository didn't take your ${n > 0 ? changes(n) : "changes"}.`;
      const said = s.said ?? undefined;
      const who = signedInAs(v, key);
      if (r) {
        const limit = /(\d+(?:\.\d+)?)\s*(MiB|MB)/.exec(said ?? "");
        const a = accountOf(v);
        const why = r.why(a).replace("{limit}", limit ? ` (the server said ${limit[1]} ${limit[2]})` : "");
        return {
          title: took,
          safe: `${why} ${who ? `${who} ` : ""}${r.todo(a).replace("{repo}", repoLabel(v.remote))} ${n > 0 ? "Your changes are kept here and go out at the next sync after that." : "Nothing is lost."}`,
          fix: r.fix === "settings" ? { id: "settings", label: "Change sign-in…" } : { id: "sync", label: "Sync now" },
          ...(said ? { said } : { details: s.reason }),
        };
      }
      // Not recognised, but the server said why: its words, in full.
      if (said && !pushAuth(v))
        return {
          title: took,
          safe: `${who ? `${who} ` : ""}${kept("once the server takes them")}`,
          fix: { id: "sync", label: "Sync now" },
          said,
        };
      return pushAuth(v)
        ? {
            title: sentence(s.reason),
            safe: `${kept("once the server lets Hopkeel in")} Check the token for ${server} in Vault settings.`,
            fix: { id: "settings", label: "Open vault settings" },
            details: s.reason,
          }
        : {
            title: sentence(s.reason),
            // Only the repository being ahead clears on its own; any other refusal needs the server's say.
            safe:
              s.kind === "Ahead"
                ? `Hopkeel gets and checks the new changes, then sends again on its own. ${kept("then")}`
                : // The server sent no words of its own: the title is all there is to say why.
                  kept("once the server takes them"),
            fix: { id: "sync", label: "Sync now" },
            details: s.reason,
          };
    }
    case "Paused":
      return {
        title: "Sync is paused for this vault on this computer.",
        safe: kept("when you resume"),
        fix: { id: "resume", label: "Resume sync" },
      };
    case "Offline":
      return {
        title: `Hopkeel can't reach ${server}.`,
        safe: kept(`when ${server} is back`),
        fix: { id: "sync", label: "Sync now" },
      };
    case "ChangesRefused":
      // The Refused block says what and why (Team.tsx); a second block would repeat it.
      return null;
    case "WaitingForReview":
      // Review alone is the Came in section's (board "Changes that came in"); a problem only when it holds sends.
      return n > 0
        ? {
            title: "Your changes wait behind changes that came in.",
            safe: `Nothing goes out while what came in waits for your review. ${kept("once you accept them below")}`,
            fix: null,
          }
        : null;
    default:
  }
  if (v.helper_sign_in || v.attention?.type === "SignIn")
    return {
      title: `Hopkeel needs your answer to reach ${server}.`,
      safe: kept("once you sign in"),
      fix: { id: "sync", label: "Sync now" },
    };
  if (v.attention?.type === "Error")
    return {
      title: sentence(v.attention.message),
      safe: kept("on the next sync"),
      fix: { id: "sync", label: "Sync now" },
    };
  return null;
}

/** Why sending can't work now, or null. */
export function sendBlocked(v: VaultSummaryDto): string | null {
  if (v.state.type === "Paused") return "Sync is paused: resume it to send.";
  if (v.state.type === "HistoryRewritten") return "Nothing can be sent while the server's history is rewritten.";
  if (v.read_only) return readOnlyWhy(v);
  return null;
}

/** The vault's state in one line: the problem, else what waits, else how it stands with its server. */
export function stateLine(v: VaultSummaryDto): string {
  const p = problemOf(v);
  if (p) return p.title.replace(/\.$/, "");
  if (v.ready_to_send > 0) return `${changes(v.ready_to_send)} ready to send`;
  if (toReview(v) > 0) return `${changes(toReview(v))} came in for review`;
  const t = syncText(v.state);
  return t.detail ? `${t.label}, ${t.detail}` : t.label;
}

/** "Server git.example.com · synced 2 min ago". */
export function serverLine(v: VaultSummaryDto, lastAt: number | undefined, now: number): string {
  if (!v.remote) return "This vault lives on this computer.";
  return `Server ${serverName(v.remote)} · ${lastAt ? `synced ${agoText(lastAt, now)}` : "not synced since you unlocked"}`;
}

/** What a Send did, in words that are true for the round it ran: "Sent" only when it went out. */
export function sentLine(state: SyncStateDto, n: number, remote: string | null): string {
  const them = changes(n);
  switch (state.type) {
    case "UpToDate":
    case "Behind":
      return `Sent ${them} just now. Teammates get them on their next sync.`;
    case "Offline":
      return `Nothing went out yet: ${them} go out when ${serverName(remote)} is back.`;
    case "WaitingForReview":
      return `Nothing went out yet: ${them} go out once you've reviewed what came in.`;
    case "Conflicts":
      return `Nothing went out yet: ${them} go out once the conflicts are resolved.`;
    case "PushFailed":
      return `Sending failed just now: ${them} go out on the next sync that gets through.`;
    default:
      return `Nothing went out yet: ${them} go out on the next sync that gets through.`;
  }
}
