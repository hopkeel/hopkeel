import { create } from "zustand";
import { listen } from "@tauri-apps/api/event";
import { REENCRYPT_EVENT, type ReencryptEvent } from "../../../bindings";
import { useHosts } from "../../../state/hosts";
import { brief, notify } from "../../notify/store";
import { runSyncNow } from "../sync";

/** The latest re-encryption event per vault (spec §6.4): the card shows it until dismissed. */
export const useReencrypt = create<{ byVault: Record<string, ReencryptEvent> }>(() => ({ byVault: {} }));

export const dismissReencrypt = (id: string) =>
  useReencrypt.setState((s) => ({ byVault: Object.fromEntries(Object.entries(s.byVault).filter(([k]) => k !== id)) }));

const plural = (n: number, one: string, many: string) => `${n} ${n === 1 ? one : many}`;
export const secretsText = (n: number) => plural(n, "secret", "secrets");
export const peopleText = (n: number) => plural(n, "person", "people");

/** Keeps the card's event, and raises the notification: a notice when done, an action item (Retry) when not pushed. */
export function onReencrypt(ev: ReencryptEvent) {
  const id = ev.vault_id;
  // A round that only recovered (or kept aside) an interrupted re-encryption's changes has no card of its own; any
  // other Done replaces the card, a Failed one included.
  const empty = ev.phase.phase === "done" && ev.secrets === 0 && !ev.subject && (ev.recovered || ev.kept_aside);
  if (!empty) useReencrypt.setState((s) => ({ byVault: { ...s.byVault, [id]: ev } }));
  const name = useHosts.getState().vaults.find((v) => v.id === id)?.name ?? "the vault";
  const failedKey = `reencrypt-failed:${id}`;
  const base = { source: name, glyph: "lock", link: { vault: { id, section: "members" } } } as const;
  const place = `${name} › Members & access`;
  if (ev.recovered)
    notify.post({
      ...base,
      kind: "notice",
      title: "Recovered your unsynced changes after an interrupted re-encryption",
      place,
      actions: [],
    });
  if (ev.kept_aside)
    notify.post({
      ...base,
      key: `reencrypt-kept:${id}`,
      kind: "action",
      title: "Some unsynced changes from an interrupted re-encryption were kept aside",
      place,
      actions: [],
    });
  if (ev.phase.phase === "done" && !empty) {
    const old = notify.find(failedKey);
    if (old) notify.resolve(old);
    const what = ev.queued
      ? `${secretsText(ev.secrets)} re-encrypted before sending`
      : `${secretsText(ev.secrets)} re-encrypted`;
    notify.post({
      ...base,
      kind: "notice",
      title: ev.subject ? `${brief(ev.subject)} removed · ${what}` : what,
      place,
      actions: [],
    });
  } else if (ev.phase.phase === "failed") {
    notify.post({
      ...base,
      key: failedKey,
      kind: "action",
      title: `Re-encryption not sent in ${brief(name)}`,
      place,
      actions: [{ label: "Retry", primary: true, run: () => void runSyncNow(id) }],
    });
  }
}

function isReencryptEvent(p: unknown): p is ReencryptEvent {
  if (typeof p !== "object" || p === null) return false;
  const r = p as Record<string, unknown>; // why: narrowed to an object just above; fields are checked below
  const phase = r.phase as Record<string, unknown> | null; // why: checked to be an object with a phase tag below
  return (
    typeof r.vault_id === "string" &&
    typeof r.secrets === "number" &&
    Array.isArray(r.rotate) &&
    typeof phase === "object" &&
    phase !== null &&
    ["running", "done", "failed"].includes(String(phase.phase))
  );
}

/** The app-wide `reencrypt` event; returns the unlisten. */
export function listenReencrypt() {
  const un = listen<unknown>(
    REENCRYPT_EVENT,
    ({ payload }) => void (isReencryptEvent(payload) && onReencrypt(payload)),
  ).catch(() => null);
  return () => void un.then((f) => f?.());
}
