import { create } from "zustand";
import type { DeepLink } from "./deepLink";

/** `icon` makes it icon-only (A-08: Retry, Reconnect), `primary` the filled text button. */
export type NoticeAction = {
  label: string;
  /** Accessible name when the label alone is ambiguous in a list ("Show" → "Show prod-db"). */
  name?: string;
  icon?: "retry" | "play";
  primary?: boolean;
  /** It opens a dialog (a confirm): the panel closes first so the dialog is on top. */
  dialog?: boolean;
  /** It takes you elsewhere (Show): the panel closes and the entry is read. */
  leaves?: boolean;
  run: () => void;
};
/** One thing the app wants to tell the person. `action`: waits for an answer (pinned, counted, never dismissed);
 * `notice`: information (dismissed, or dropped after a day). */
export type Notice = {
  id: string;
  kind: "action" | "notice";
  title: string;
  source: string;
  at: number;
  link: DeepLink;
  actions: NoticeAction[];
  read: boolean;
  /** Action items only: hidden (not counted, not announced) until this time. Memory only. */
  snoozedUntil?: number;
  /** Posting the same key again returns the live notice instead of a second one. */
  key?: string;
  /** The host whose OS mark leads the source line. */
  hostId?: string;
  /** The mark when there is no host: the Run tab, the Keychain, the vault, the app. */
  glyph?: "run" | "key" | "lock" | "app";
  /** Source-line parts between the source and the age: "Docker", "4 hosts". */
  meta?: string[];
  /** A source-line part shown in amber, right after the source: "2 security-relevant". */
  warn?: string;
  /** Where the link goes, in words: the row's tooltip ("Opens prod-db › Files"). */
  place?: string;
};
export type NoticeInput = Omit<Notice, "id" | "at" | "read">;

export const DAY_MS = 24 * 3600_000;
export const HOUR_MS = 3600_000;

export const useNotices = create<{ items: Notice[] }>(() => ({ items: [] }));

let seq = 0;
const fresh = (items: Notice[], now: number) => items.filter((n) => n.kind === "action" || now - n.at < DAY_MS);

const timers = new Map<string, ReturnType<typeof setTimeout>>();
const forget = (id: string) => {
  clearTimeout(timers.get(id));
  timers.delete(id);
};
/** One timer per snoozed item. A timer that fires a hair early re-arms for the rest, so nothing stays snoozed. */
function arm(id: string, until: number) {
  forget(id);
  timers.set(
    id,
    setTimeout(
      () => {
        const n = useNotices.getState().items.find((x) => x.id === id);
        if (!n?.snoozedUntil) return void timers.delete(id);
        if (n.snoozedUntil > Date.now()) return arm(id, n.snoozedUntil);
        timers.delete(id);
        useNotices.setState((s) => ({
          items: s.items.map((x) => (x.id === id ? { ...x, snoozedUntil: undefined } : x)),
        }));
      },
      Math.max(until - Date.now(), 0),
    ),
  );
}

export const notify = {
  post(n: NoticeInput): string {
    const now = Date.now();
    const dup = n.key ? useNotices.getState().items.find((x) => x.key === n.key) : undefined;
    if (dup) return dup.id;
    const id = `n${++seq}`;
    useNotices.setState((s) => ({
      items: [{ ...n, id, at: now, read: false }, ...fresh(s.items, now)],
    }));
    return id;
  },
  /** The live notice posted under `key`. */
  find(key: string): string | undefined {
    return useNotices.getState().items.find((n) => n.key === key)?.id;
  },
  /** The answer came (or the cause went away): the item leaves, whatever its kind. */
  resolve(id: string) {
    forget(id);
    useNotices.setState((s) => ({ items: s.items.filter((n) => n.id !== id) }));
  },
  /** Action items only: out of the count and the panel for an hour, then back, pinned and announced again. */
  snooze(id: string) {
    const until = Date.now() + HOUR_MS;
    let done = false;
    useNotices.setState((s) => ({
      items: s.items.map((n) => {
        if (n.id !== id || n.kind !== "action" || n.snoozedUntil) return n;
        done = true;
        return { ...n, snoozedUntil: until };
      }),
    }));
    if (done) arm(id, until);
  },
  /** The vault locked: every snooze ends. */
  wakeAll() {
    for (const id of [...timers.keys()]) forget(id);
    useNotices.setState((s) => ({
      items: s.items.map((n) => (n.snoozedUntil ? { ...n, snoozedUntil: undefined } : n)),
    }));
  },
  /** Notices only: an action item leaves through `resolve`. */
  dismiss(id: string) {
    useNotices.setState((s) => ({
      items: s.items.filter((n) => n.id !== id || n.kind === "action"),
    }));
  },
};
export const markAllRead = () =>
  useNotices.setState((s) => ({
    items: s.items.map((n) => (n.read ? n : { ...n, read: true })),
  }));
export const markRead = (id: string) =>
  useNotices.setState((s) => ({
    items: s.items.map((n) => (n.id === id && !n.read ? { ...n, read: true } : n)),
  }));

/** Action items waiting for an answer now: a snoozed one is not. */
export const pending = (items: readonly Notice[]) => items.filter((n) => n.kind === "action" && !n.snoozedUntil);
export const pendingCount = (items: readonly Notice[]) => pending(items).length;

/** "Needs an answer", "Now" (under an hour), "Earlier today"; newest first; notices past a day are left out. */
export function groupNotices(items: readonly Notice[], now: number) {
  const sorted = fresh([...items], now).sort((a, b) => b.at - a.at);
  return {
    ask: pending(sorted),
    now: sorted.filter((n) => n.kind === "notice" && now - n.at < HOUR_MS),
    earlier: sorted.filter((n) => n.kind === "notice" && now - n.at >= HOUR_MS),
  };
}

export const ago = (at: number, now: number) => {
  const m = Math.floor((now - at) / 60_000);
  return m < 1 ? "now" : m < 60 ? `${m} min` : `${Math.floor(m / 60)} h`;
};

/** Backend or remote text in a title: its first line, at most 120 characters (it feeds aria-labels). */
export const brief = (t: string) => (t.split("\n")[0] ?? "").trim().slice(0, 120);
