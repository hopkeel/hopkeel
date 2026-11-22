import type { CopyToVaultDto, EncryptedForDto, NotCopiedDto } from "../../bindings";
import { encryptedFor } from "../vaults/FirstSecret";
import type { CopyMove } from "./clipboard";

/** "1 host", "3 hosts". */
export const n = (count: number, one: string, many = `${one}s`) => `${count} ${count === 1 ? one : many}`;

/** A jump host copied along ("Also copy bastion-eu"): never moved, it stays where it is. */
export type Along = { readonly id: string; readonly label: string };

/** One line for a person, as core words it: "jump host bastion-eu". */
export function notCopiedText(x: NotCopiedDto): string {
  switch (x.kind) {
    case "JumpHost":
      return `jump host ${x.label}`;
    case "KnownHost":
      return x.different_key
        ? `known host ${x.host}:${x.port} (the target has a different key for it)`
        : `known host ${x.host}:${x.port} (connect once to trust its key here)`;
    case "InheritedSettings":
      return `settings inherited from folder ${x.folder.join("/")} (set them on the copy)`;
    case "AutoStart":
      return `tunnel ${x.tunnel} won't start on its own (the original does)`;
    case "RunOnConnect":
      return `Run on connect on ${x.host}: set by others is not copied`;
  }
}

/** The hosts the person picked, without those copied along (review F4). */
export const pickedHosts = (dto: CopyToVaultDto, along: readonly Along[]) => Math.max(0, dto.hosts - along.length);

/** "Move 4 hosts, copy bastion-eu", "Copy 4 hosts and bastion-eu": what the confirm asks. */
export function whatGoes(mode: CopyMove["mode"], dto: CopyToVaultDto, along: readonly Along[]): string {
  const hosts = n(pickedHosts(dto, along), "host");
  const labels = along.map((a) => a.label).join(", ");
  if (!labels) return `${mode === "move" ? "Move" : "Copy"} ${hosts}`;
  return mode === "move" ? `Move ${hosts}, copy ${labels}` : `Copy ${hosts} and ${labels}`;
}

/** The confirm's rows: what moves or is copied, what is copied instead and why, what is reused or left out. */
export function confirmRows(
  mode: CopyMove["mode"],
  dto: CopyToVaultDto,
  along: readonly Along[],
): { name: string; what: string }[] {
  const kept = (kind: string) => dto.still_used.filter((x) => x.startsWith(`${kind} `)).length;
  const ids = Math.max(0, dto.identities - kept("identity"));
  const keys = Math.max(0, dto.keys - kept("key"));
  const idKeys = [ids && n(ids, "identity", "identities"), keys && n(keys, "key")].filter(Boolean).join(" and ");
  return [
    { name: n(pickedHosts(dto, along), "host"), what: mode },
    ...along.map((a) => ({ name: a.label, what: mode === "move" ? "copy: jump host, stays here" : "copy: jump host" })),
    // Those still used here are copied and listed on their own row below, with why.
    ...(idKeys ? [{ name: idKeys, what: mode }] : []),
    ...(dto.secrets ? [{ name: n(dto.secrets, "saved secret"), what: mode }] : []),
    ...dto.still_used.map((s) => {
      const [name = s, why = ""] = s.split(/: (.*)/s);
      return { name, what: `copy: ${why.replace(/^copied, /, "")}` };
    }),
    ...dto.reused.map((r) => ({ name: r, what: "already there" })),
    ...dto.not_copied.filter((x) => x.kind !== "JumpHost").map((x) => ({ name: notCopiedText(x), what: "left out" })),
  ];
}

/** Who one folder's secrets are encrypted for, short: "Priya, Ben and you", "you", or not known yet. */
const whoShort = (names: readonly string[] | null) =>
  !names ? "not confirmed yet" : names.length ? `${names.join(", ")} and you` : "you";

/**
 * "Encrypted for …" (R2's words) when every folder written has the same readers; else one entry per folder (review F5):
 * "Encrypted per folder. aria/prod: Priya and you; aria/staging: you." Null when nothing is written to name.
 */
export function encryptedLine(per: readonly EncryptedForDto[]): string | null {
  const [first, ...rest] = per;
  if (!first) return null;
  const same = rest.every((x) => JSON.stringify(x.names) === JSON.stringify(first.names));
  if (same) return encryptedFor(first.names);
  return `Encrypted per folder. ${per.map((x) => `${x.folder.join("/")}: ${whoShort(x.names)}`).join("; ")}.`;
}
