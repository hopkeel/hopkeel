import type { CredentialKind, RotateKind, RotationItemDto, RotationListDto } from "../../../bindings";

const plural = (n: number, w: string) => `${n} ${w}${n === 1 ? "" : "s"}`;

const KIND: Record<RotateKind, string> = {
  SshKey: "SSH key",
  Password: "Login password",
  ProxyPassword: "Proxy password",
  OneTimeCode: "One-time code secret",
  Variable: "Sealed value",
  Passphrase: "Key passphrase",
  Secret: "Sealed value",
};

/** "SSH key, used by 4 hosts", "Login password", "Sealed value API_TOKEN". */
export function kindText(i: Readonly<RotationItemDto>): string {
  if (i.kind === "SshKey") return `SSH key, used by ${plural(i.hosts, "host")}`;
  if (i.kind === "Variable" && i.variable) return `Sealed value ${i.variable}`;
  return KIND[i.kind];
}

/** "just now", "5 minutes ago", "3 hours ago", "2 days ago", from unix seconds. */
export function sinceText(at: number, now: number): string {
  const m = Math.floor((now - at * 1000) / 60_000);
  if (m < 1) return "just now";
  if (m < 60) return `${plural(m, "minute")} ago`;
  const h = Math.floor(m / 60);
  return h < 24 ? `${plural(h, "hour")} ago` : `${plural(Math.floor(h / 24), "day")} ago`;
}

/** "Changed by you, just now", "Changed by Priya, 2 days ago", "Changed". */
export function doneText(i: Readonly<RotationItemDto>, now: number): string {
  const who = i.changed_by_you ? "you" : i.changed_by;
  const when = i.changed_at == null ? null : sinceText(i.changed_at, now);
  return ["Changed", who && ` by ${who}`, when && `, ${when}`].filter(Boolean).join("");
}

const day = (at: number) => new Date(at * 1000).toLocaleDateString("en-GB", { day: "numeric", month: "long" });

/** Who went, as the list's intro opens: "Marco left on 22 November" or "Marco's marco-laptop was removed on 22 November". */
export function leftText(l: Readonly<RotationListDto>): string {
  return l.device ? `${l.name}'s ${l.device} was removed on ${day(l.at)}` : `${l.name} left on ${day(l.at)}`;
}

/** The connecting view's name for a saved credential: "password", "key", "one-time code", "proxy password". */
export const CREDENTIAL: Record<CredentialKind, string> = {
  Password: "password",
  Key: "key",
  OneTimeCode: "one-time code",
  ProxyPassword: "proxy password",
};
