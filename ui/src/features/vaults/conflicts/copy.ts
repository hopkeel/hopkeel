import type { ConflictDto, ConflictFieldDto, SyncStateDto } from "../../../bindings";

const plural = (n: number, one: string, many: string) => `${n} ${n === 1 ? one : many}`;

/** A field's key as one string (the record key the flyover keeps its picks under). */
export const keyOf = (f: Readonly<{ key: readonly string[] }>) => f.key.join(".");

/** The other side in words: the person, another of this person's devices, or "the server" when the team's verifier
 * names no one. */
export const otherSide = (d: ConflictDto) => d.theirs_by ?? "the server";

/** The lead line (M3Conflicts): who changed the host, how much merged on its own, what is left. */
export function lead(d: ConflictDto): string {
  const both = d.theirs_own
    ? `This device and ${d.theirs_by ?? "another of your devices"} both changed ${d.host_label}`
    : d.theirs_by
      ? `You and ${d.theirs_by} both changed ${d.host_label}`
      : `${d.host_label} changed here and on the server`;
  const tail = `Nothing syncs for ${d.host_label} until you resolve it.`;
  if (d.whole_file) return `${both} since the last sync: keep yours or theirs. ${tail}`;
  const merged = d.auto.filter((a) => a.from !== "same").length;
  return `${both} since the last sync. ${plural(merged, "field merged on its own", "fields merged on their own")}; ${plural(d.fields.length, "needs you", "need you")}. ${tail}`;
}

/** What a resolve did, by the round after it: "pushed" only when the round says so. */
export function outcome(label: string, state: SyncStateDto | null): string {
  switch (state?.type) {
    case "UpToDate":
    case "Conflicts":
      return `${label} is resolved and pushed.`;
    case "Offline":
      return `${label} is resolved. It reaches the team at the next sync.`;
    case "LocalChangesRefused":
      return `${label} is resolved on this computer, but the team won't accept your changes: ${state.reason}.`;
    default:
      return `${label} is resolved on this computer. It isn't with the team yet: see the vault's sync status.`;
  }
}

/** After a reload: the fields whose sides didn't change keep their picks, edits and errors; the rest start over. */
export function keepUnchanged<T>(
  was: readonly ConflictFieldDto[],
  now: readonly ConflictFieldDto[],
  by: Readonly<Record<string, T>>,
): Record<string, T> {
  const same = new Set(
    now.filter((f) => was.some((w) => keyOf(w) === keyOf(f) && w.mine === f.mine && w.theirs === f.theirs)).map(keyOf),
  );
  return Object.fromEntries(Object.entries(by).filter(([k]) => same.has(k)));
}
