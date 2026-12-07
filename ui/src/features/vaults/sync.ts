import { useEffect, useState } from "react";
import { create } from "zustand";
import { listen } from "@tauri-apps/api/event";
import { commands, SYNC_EVENT, type SyncEvent, type SyncStateDto } from "../../bindings";
import { errText, useHosts } from "../../state/hosts";
import { useUi } from "../../state/ui";
import { openDeepLink } from "../notify/deepLink";
import { openResolve } from "./conflicts/store";
import { openSyncCenter } from "./center/store";
import { brief, notify, useNotices } from "../notify/store";

type SyncUi = {
  /** Vaults with a user-started Sync now in flight. */
  running: Record<string, true>;
  /** Unix seconds of each vault's last round. */
  lastAt: Record<string, number>;
  /** What a command on the vault refused with (Busy, Paused…), until the next attempt. */
  fail: Record<string, string>;
  /** Verified changes that came in and applied on their own since Activity was last opened (owner R2 F). */
  cameIn: Record<string, number>;
};

export const useSync = create<SyncUi>(() => ({
  running: {},
  lastAt: {},
  fail: {},
  cameIn: {},
}));

/** `n` more verified changes came in to vault `id`. */
export const cameIn = (id: string, n: number) =>
  useSync.setState((s) => ({ cameIn: { ...s.cameIn, [id]: (s.cameIn[id] ?? 0) + n } }));
/** Activity was opened on vault `id`: what came in has been seen. */
export const seenCameIn = (id: string) => useSync.setState((s) => ({ cameIn: without(s.cameIn, id) }));

const without = <T>(o: Record<string, T>, id: string) =>
  Object.fromEntries(Object.entries(o).filter(([k]) => k !== id));
const patchVault = (id: string, patch: Partial<{ state: SyncStateDto; attention: null }>) =>
  useHosts.setState((s) => ({
    vaults: s.vaults.map((v) => (v.id === id ? { ...v, ...patch } : v)),
  }));
const clear = (key: string) => {
  const id = notify.find(key);
  if (id) notify.resolve(id);
};

/** Syncs now (user-started: it may prompt). A second press while it runs does nothing. */
export async function runSyncNow(id: string): Promise<void> {
  if (useSync.getState().running[id]) return;
  useSync.setState((s) => ({
    running: { ...s.running, [id]: true },
    fail: without(s.fail, id),
  }));
  try {
    patchVault(id, { state: await commands.syncNow(id), attention: null });
  } catch (e) {
    // Busy: a background round holds the vault; its event follows. Other refusals show in the popover.
    useSync.setState((s) => ({ fail: { ...s.fail, [id]: errText(e) } }));
  } finally {
    useSync.setState((s) => ({ running: without(s.running, id) }));
  }
}

/** The failed round's `Sync now` takes the user to the vault's changes; Review and Resolve… land on the same section. */
const toChanges = (id: string) => () =>
  useHosts.getState().vaults.find((v) => v.id === id)?.role === "owner"
    ? openDeepLink({ vault: { id, section: "changes" } })
    : openSyncCenter(id);

const UNRELATED = /unrelated history/;
/** More change groups than this in one round get one notice for the lot. */
const MAX_GROUP_NOTICES = 5;

/** Each vault's review token from its last round (see `SyncEvent.review`). */
const reviewSeen = new Map<string, string>();
/** The lock count `reviewSeen` was filled under: a lock drops every token (M-F). */
let reviewLocks = -1;

/** A removed vault's token goes with it, so a vault added back with the same id reloads. */
export function forgetReview(id: string) {
  reviewSeen.delete(id);
}

/** Footer state, then the notices each round raises: one keyed action item per vault for review, conflicts and sign-in
 * (a repeated round never stacks a second), one notice per distinct error, and a notice for applied changes. Offline
 * is never a notice. */
export function onSyncEvent(ev: SyncEvent) {
  const id = ev.vault_id;
  const name = useHosts.getState().vaults.find((v) => v.id === id)?.name ?? "the vault";
  // Host badges follow what waits for review (M3Signing): reload hosts only when the vault's review token moves (the
  // last fetch, the trusted head or this device's acceptances changed), as well as after applied changes.
  const locks = useUi.getState().locks;
  if (locks !== reviewLocks) {
    reviewSeen.clear();
    reviewLocks = locks;
  }
  const reviewMoved = reviewSeen.get(id) !== ev.review;
  reviewSeen.set(id, ev.review);
  useHosts.setState((s) => ({
    vaults: s.vaults.map((v) => (v.id === id ? { ...v, state: ev.state, attention: ev.attention } : v)),
  }));
  useSync.setState((s) => ({ lastAt: { ...s.lastAt, [id]: ev.at } }));
  const base = { source: name, glyph: "lock" } as const;
  const link = { vault: { id, section: "changes" } } as const;
  const k = {
    review: `sync-review:${id}`,
    conflict: `sync-conflict:${id}`,
    signin: `sync-signin:${id}`,
    history: `sync-history:${id}`,
    refused: `sync-refused:${id}`,
    outside: `sync-outside:${id}`,
  };
  const toOverview = () => openDeepLink({ vault: { id, section: "overview" } });
  if (ev.state.type === "WaitingForReview")
    notify.post({
      ...base,
      key: k.review,
      kind: "action",
      title: brief(ev.detail),
      link,
      place: `${name} › Changes`,
      actions: [{ label: "Review", primary: true, run: toChanges(id) }],
    });
  else clear(k.review);
  if (ev.state.type === "Conflicts")
    notify.post({
      ...base,
      key: k.conflict,
      kind: "action",
      title: brief(ev.detail),
      link: { conflict: { vault: id } },
      place: `${name} › Resolve conflict`,
      actions: [{ label: "Resolve…", primary: true, run: () => void openResolve(id) }],
    });
  else clear(k.conflict);
  // The footer lives in the Hosts nav only: these two must reach the person from any tab.
  if (ev.state.type === "HistoryRewritten")
    notify.post({
      ...base,
      key: k.history,
      kind: "action",
      // A recovered device refusing the old history names why (Task 15r): its text, not the generic one.
      title: UNRELATED.test(ev.detail) ? brief(ev.detail) : `Repository history rewritten in ${brief(name)}`,
      link: { vault: { id, section: "overview" } },
      place: `${name} › Overview`,
      actions: [{ label: "What now?", primary: true, run: toOverview }],
    });
  else clear(k.history);
  if (ev.state.type === "LocalChangesRefused")
    notify.post({
      ...base,
      key: k.refused,
      kind: "action",
      title: `${ev.state.count} of your changes weren't accepted in ${brief(name)}`,
      link: { vault: { id, section: "overview" } },
      place: `${name} › Overview`,
      actions: [{ label: "Details", primary: true, run: toOverview }],
    });
  else clear(k.refused);
  if (ev.attention?.type === "SignIn")
    notify.post({
      ...base,
      key: k.signin,
      kind: "action",
      title: `Sign in to sync ${brief(name)}`,
      link: { vault: { id, section: "overview" } },
      place: `${name} › Overview`,
      actions: [{ label: "Sync now", primary: true, run: () => void runSyncNow(id) }],
    });
  else clear(k.signin);
  // A team vault refused a change from outside it (owner 2026-11-23): said once, Show opens the Sync center there.
  if (ev.action === "Refused")
    notify.post({
      ...base,
      key: k.outside,
      kind: "notice",
      title: brief(ev.detail),
      link: { tab: "tool:sync" },
      place: "Sync center",
      actions: [{ label: "Show", primary: true, run: () => openSyncCenter(id) }],
    });
  const err = ev.attention?.type === "Error" ? `sync-error:${id}:${ev.attention.message}` : null;
  for (const n of useNotices.getState().items)
    if (n.key?.startsWith(`sync-error:${id}:`) && n.key !== err) notify.resolve(n.id);
  if (err)
    notify.post({
      ...base,
      key: err,
      kind: "notice",
      title: brief(ev.detail),
      link: { vault: { id, section: "overview" } },
      place: `${name} › Overview`,
      actions: [],
    });
  // One notice per change group (M3Summaries A), the round's first on top; a round that applied many says so once.
  const groups = ev.groups.length > MAX_GROUP_NOTICES ? [] : [...ev.groups].reverse();
  for (const g of groups)
    notify.post({
      ...base,
      kind: "notice",
      title: brief(g.text),
      warn: g.security > 0 ? `${g.security} security-relevant` : undefined,
      link: { vault: { id, section: "activity", change: g.change } },
      place: `${name} › Activity › ${g.short}`,
      actions: [],
    });
  if (ev.groups.length > MAX_GROUP_NOTICES) {
    const security = ev.groups.reduce((n, g) => n + g.security, 0);
    notify.post({
      ...base,
      kind: "notice",
      title: `${ev.groups.length} changes synced in ${brief(name)}`,
      warn: security > 0 ? `${security} security-relevant` : undefined,
      link: { vault: { id, section: "activity" } },
      place: `${name} › Activity`,
      actions: [],
    });
  }
  if (ev.applied > 0) cameIn(id, ev.applied);
  if (ev.applied > 0 || reviewMoved) void useHosts.getState().refresh();
}

function isSyncEvent(p: unknown): p is SyncEvent {
  if (typeof p !== "object" || p === null) return false;
  const r = p as Record<string, unknown>; // why: narrowed to an object just above; fields are checked below
  return (
    typeof r.vault_id === "string" &&
    typeof r.state === "object" &&
    typeof r.at === "number" &&
    typeof r.applied === "number" &&
    Array.isArray(r.groups)
  );
}

/** The app-wide `sync-round` event; returns the unlisten. */
export function listenSync() {
  const un = listen<unknown>(SYNC_EVENT, ({ payload }) => void (isSyncEvent(payload) && onSyncEvent(payload))).catch(
    () => null,
  );
  return () => void un.then((f) => f?.());
}

const failWith = (id: string, e: unknown) => useSync.setState((s) => ({ fail: { ...s.fail, [id]: errText(e) } }));

/** Pause or resume sync for the vault on this computer; the list then shows the new state. */
export async function setPaused(id: string, paused: boolean): Promise<void> {
  try {
    await (paused ? commands.pauseSync(id) : commands.resumeSync(id));
  } catch (e) {
    failWith(id, e);
  }
  await useHosts.getState().refresh();
}

/** The admin's "Push my version" after the confirm; resolves the error text for the dialog, else null. */
export async function pushMine(id: string): Promise<string | null> {
  try {
    patchVault(id, {
      state: await commands.pushMyVersion(id, true),
      attention: null,
    });
    return null;
  } catch (e) {
    return errText(e);
  }
}

/** "Discard…" after the confirm: the refused changes go to a recovery copy. */
export async function discardLocal(id: string): Promise<string | null> {
  try {
    await commands.discardLocalChanges(id, true);
  } catch (e) {
    return errText(e);
  }
  await useHosts.getState().refresh();
  return null;
}

/** The time, refreshed every half minute, for "2 min ago". */
export function useNow(): number {
  const [now, setNow] = useState(Date.now);
  useEffect(() => {
    const t = setInterval(() => setNow(Date.now()), 30_000);
    return () => clearInterval(t);
  }, []);
  return now;
}
