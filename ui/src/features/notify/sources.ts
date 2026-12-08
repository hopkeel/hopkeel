// The app events that surface in the notification panel. Each watches the store that already holds the fact, so the
// behaviour that raised it (a dialog, a closed card, a row) stays as it was; the panel is the queued surface.
import { commands } from "../../bindings";
import { useSessions, type Session } from "../../state/sessions";
import { useUi } from "../../state/ui";
import { useEdits } from "../files/useEdits";
import { transferAction, useFiles, type Row } from "../files/useSftp";
import { isFailed, endedBadly, isEnded, rerunFailed, useRuns } from "../snippets/runs";
import { useTunnels } from "../tunnels/store";
import { LOCAL_ANSWER, answerAsk, prefsOf, useExtStore, useExtVersion } from "../../extensions/prefs";
import { listExtensions } from "../../extensions/registry";
import { place } from "../../extensions/session";
import { useHosts } from "../../state/hosts";
import { openDeepLink } from "./deepLink";
import { checkTokenMoves } from "../vaults/TokenChoice";
import { brief, notify, useNotices } from "./store";

const sessionOfTab = (tab: string): Session | undefined =>
  Object.values(useSessions.getState().sessions).find((s) => s.tab === tab);
const clear = (key: string) => {
  const id = notify.find(key);
  if (id) notify.resolve(id);
};

// Transfer conflicts (action items, answered here or in the dialog) and failures (notices with Retry).
const CHOICES = [
  ["Replace", "Replace"],
  ["KeepBoth", "Keep both"],
  ["Skip", "Skip"],
] as const;
export function transferNotices(rows: Record<string, Row>, prev: Record<string, Row>) {
  for (const r of Object.values(rows)) {
    const t = r.state.type;
    if (t === prev[r.id]?.state.type) continue;
    // Any other state ends a conflict's wait (answered in the dialog or here): its item leaves.
    const was = prev[r.id]?.state.type;
    if (was === "Conflict") clear(`xfer-conflict:${r.id}`);
    if (was === "Failed") clear(`xfer-fail:${r.id}`);
    const s = sessionOfTab(r.tabId);
    const where = {
      source: s?.title ?? r.who,
      ...(s?.hostId ? { hostId: s.hostId } : {}),
    };
    const path = r.target || undefined;
    if (t === "Conflict" && r.state.type === "Conflict") {
      const name = r.state.data.name;
      notify.post({
        key: `xfer-conflict:${r.id}`,
        kind: "action",
        title: `${brief(name)} already exists`,
        ...where,
        link: { tab: r.tabId, view: "core.files", ...(path ? { path } : {}) },
        place: `${where.source} › Files${path ? ` › ${path}` : ""}`,
        actions: CHOICES.map(([choice, label]) => ({
          label,
          primary: choice === "KeepBoth",
          run: () => void commands.transferResolve(r.id, choice, false).catch(() => {}),
        })),
      });
    } else if (t === "Failed") {
      notify.post({
        key: `xfer-fail:${r.id}`,
        kind: "notice",
        title: `${r.dir === "Up" ? "Upload" : "Download"} failed: ${brief(r.label)}`,
        ...where,
        link: { tab: r.tabId, view: "core.files", ...(path ? { path } : {}) },
        place: `${where.source} › Files › Transfers`,
        actions: [
          {
            label: `Retry ${r.label}`,
            icon: "retry",
            run: () => void transferAction(r, "Resume"),
          },
        ],
      });
    }
  }
  for (const id of Object.keys(prev)) {
    if (rows[id]) continue;
    clear(`xfer-conflict:${id}`);
    clear(`xfer-fail:${id}`);
  }
}
useFiles.subscribe((s, p) => s.rows !== p.rows && transferNotices(s.rows, p.rows));

// Connections: gave up retrying, and a host key that changed.
useSessions.subscribe((s, p) => {
  for (const [id, x] of Object.entries(s.sessions)) {
    const was = p.sessions[id];
    const gaveUp = x.state === "closed" && !!x.retry && !x.retry.at;
    if (gaveUp && !(was?.state === "closed" && was.retry && !was.retry.at))
      notify.post({
        key: `gaveup:${id}`,
        kind: "notice",
        title: `Gave up after ${x.retry?.n ?? 6} tries`,
        source: x.title,
        ...(x.hostId ? { hostId: x.hostId } : {}),
        link: { tab: x.tab, pane: id },
        place: `${x.title} › closed card`,
        actions: [
          {
            label: `Reconnect ${x.title}`,
            icon: "play",
            run: () => useSessions.getState().reconnect(id),
          },
        ],
      });
    else if (!gaveUp) clear(`gaveup:${id}`);
    const mismatch = x.state === "closed" && x.error?.kind === "HostKeyMismatch";
    if (mismatch && x.error)
      notify.post({
        key: `hostkey:${id}`,
        kind: "action",
        title: `Host key of ${brief(x.error.details?.host ?? x.title)} changed · blocked`,
        source: x.title,
        ...(x.hostId ? { hostId: x.hostId } : {}),
        link: x.hostId ? { tab: "hosts", section: `host:${x.hostId}` } : { tab: x.tab, pane: id },
        place: `Hosts › ${x.title} › Host key`,
        actions: x.hostId
          ? [
              {
                label: "Review key",
                run: () => openDeepLink({ tab: "hosts", section: `host:${x.hostId}` }),
              },
            ]
          : [],
      });
    else clear(`hostkey:${id}`);
  }
  for (const id of Object.keys(p.sessions)) {
    if (s.sessions[id]) continue;
    clear(`gaveup:${id}`);
    clear(`hostkey:${id}`);
  }
});

// Tunnels that stopped on an error.
useTunnels.subscribe((s, p) => {
  for (const r of s.rows) {
    const was = p.rows.find((x) => x.id === r.id && x.host_id === r.host_id);
    if (r.state !== "error" || was?.state === "error" || !was) continue;
    notify.post({
      kind: "notice",
      title: `Tunnel ${r.bind_port} → ${r.target_host ?? "remote"}${r.target_port ? `:${r.target_port}` : ""} stopped${r.error ? `: ${brief(r.error)}` : ""}`,
      source: r.through_host ?? r.label,
      ...(r.host_id ? { hostId: r.host_id } : {}),
      link: r.host_id ? { tab: "hosts", section: `host:${r.host_id}` } : {},
      place: `${r.through_host ?? "Hosts"} › Tunnels`,
      actions: [],
    });
  }
});

// A run whose last host ended.
useRuns.subscribe((s, p) => {
  for (const r of s.runs) {
    const was = p.runs.find((x) => x.key === r.key);
    if (!was || was.hosts.every((h) => isEnded(h.state)) || !r.hosts.every((h) => isEnded(h.state))) continue;
    const bad = r.hosts.filter((h) => isFailed(h.state) || endedBadly(h.state)).length;
    notify.post({
      kind: "notice",
      title: `${r.command} finished${bad ? ` · ${bad} of ${r.hosts.length} hosts failed` : ""}`,
      source: "Run",
      glyph: "run",
      meta: [`${r.hosts.length} host${r.hosts.length === 1 ? "" : "s"}`],
      link: { tab: "tool:run" },
      place: `Run tab › ${r.command}`,
      actions: r.hosts.some((h) => isFailed(h.state)) ? [{ label: "Re-run failed", run: () => rerunFailed(r) }] : [],
    });
  }
});

// Edits: saved to the server, or refused because the server's copy changed.
useEdits.subscribe((s, p) => {
  for (const [key, r] of Object.entries(s.rows)) {
    if (r.note === p.rows[key]?.note) continue;
    const t = sessionOfTab(r.tabId);
    const base = {
      source: t?.title ?? "Files",
      ...(t?.hostId ? { hostId: t.hostId } : {}),
      link: { tab: r.tabId, view: "core.files" },
      place: `${t?.title ?? "Files"} › Files › Editing`,
      actions: [],
    };
    if (r.note.startsWith("saved "))
      notify.post({
        ...base,
        key: `edit:${key}`,
        kind: "notice",
        title: `Edit synced: ${brief(r.name)}`,
      });
    else if (r.note.includes("Changed on the server"))
      notify.post({
        ...base,
        key: `editchg:${key}`,
        kind: "notice",
        title: "Changed on the server since you opened it",
        meta: [r.name],
      });
  }
});

// The vault locked: the unlock screen is what answers it.
useUi.subscribe((s, p) => {
  if (s.locks !== p.locks) {
    notify.wakeAll();
    notify.post({
      kind: "notice",
      title: "Vault locked",
      source: "Hopkeel",
      glyph: "lock",
      link: {},
      actions: [],
    });
  }
});

// Extension questions come from state, not from a prompt being on screen: for every open session whose host (or this
// computer) an "ask" extension has no answer for, one action item. It leaves on the answer, when the extension stops
// asking, when the host is deleted, or when no session on it is open.
function syncAsks() {
  const { hosts } = useHosts.getState();
  const prefs = useExtStore.getState();
  const want = new Map<string, { ext: string; name: string; label: string; answer: string }>();
  for (const m of listExtensions()) {
    const p = prefsOf(prefs, m.id);
    if (!p.on || p.where.mode !== "ask") continue;
    for (const s of Object.values(useSessions.getState().sessions)) {
      const local = !!s.target.local;
      const host = local ? null : hosts.find((h) => h.id === s.hostId);
      if (!local && !host) continue;
      const answer = local ? LOCAL_ANSWER : (host?.id ?? "");
      if (p.answers[answer] === undefined)
        want.set(`ask:${m.id}:${answer}`, {
          ext: m.id,
          name: m.name,
          label: local ? place(true) : (host?.label ?? ""),
          answer,
        });
    }
  }
  for (const n of useNotices.getState().items) if (n.key?.startsWith("ask:") && !want.has(n.key)) notify.resolve(n.id);
  for (const [key, q] of want)
    notify.post({
      key,
      kind: "action",
      title: `Allow ${q.name} on ${brief(q.label)}?`,
      source: q.label,
      meta: [q.name],
      link: { settings: ["extensions", q.ext] },
      place: `Settings › Extensions › ${q.name}`,
      actions: [
        { label: "Allow", run: () => answerAsk(q.ext, q.answer, true) },
        { label: "Not here", run: () => answerAsk(q.ext, q.answer, false) },
      ],
    });
}
useExtStore.subscribe(syncAsks);
useExtVersion.subscribe(syncAsks);
useSessions.subscribe((s, p) => s.sessions !== p.sessions && syncAsks());
useHosts.subscribe((s, p) => s.hosts !== p.hosts && syncAsks());

// Owner ruling S(c): once the vaults are listed after unlock, and after each round that brings the personal vault up to
// date (another device may have named or chosen a token), this computer's access tokens move over.
useHosts.subscribe((s, p) => {
  const personal = s.vaults[0];
  if (!personal || s.vaults === p.vaults) return;
  const was = p.vaults[0];
  if (!was || (personal.state.type === "UpToDate" && was.state.type !== "UpToDate")) void checkTokenMoves();
});
