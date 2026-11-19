import { Channel } from "@tauri-apps/api/core";
import { create } from "zustand";
import { commands, type RunEvent, type RunState } from "../../bindings";
import { errText, useHosts } from "../../state/hosts";
import { useUi } from "../../state/ui";

export type HostRun = { readonly hostId: string; readonly label: string; state: RunState; warning: string | null };
/** One multi-host run as the Run tab shows it; `key` is local, `runId` arrives once the backend accepted it. */
export type Run = {
  readonly key: number;
  runId: string | null;
  readonly command: string;
  hosts: readonly HostRun[];
  /** Why the backend refused the whole run. */
  error: string | null;
};

type Store = {
  /** Newest first. */
  runs: readonly Run[];
  /** The Hosts tab's checked hosts, for the palette's "Run on selected hosts…". */
  selected: readonly string[];
  /** What the run dialog is open for: its hosts, and for "Run again…" the command to start from. */
  dialog: RunDialogArgs | null;
};

export type RunDialogArgs = { readonly hostIds: readonly string[]; readonly command?: string };
/** Runs kept in the Run tab; older ones drop off. */
const KEEP_RUNS = 10;

export const useRuns = create<Store>(() => ({ runs: [], selected: [], dialog: null }));

// A lock cancels every run in the backend; the results (remote output) go with it.
useUi.subscribe((s, p) => {
  if (s.locks !== p.locks) useRuns.setState({ runs: [], selected: [], dialog: null });
});

export const openRunDialog = (hostIds: readonly string[], command?: string) => {
  if (hostIds.length) useRuns.setState({ dialog: { hostIds, command } });
};

export const isEnded = (s: RunState) => s.type === "Done" || s.type === "Failed";
/** The command never ran or never finished (P35): what "Re-run failed" runs again. */
export const isFailed = (s: RunState) => s.type === "Failed";
/** Ran, but ended badly: a non-zero exit or a signal. Not re-run by "Re-run failed". */
export const endedBadly = (s: RunState) => s.type === "Done" && (s.data.signal !== null || (s.data.exit ?? 0) !== 0);

const TYPES = new Set(["Queued", "Connecting", "Running", "Done", "Failed"]);
/** A channel payload (TS-10): the fields the store reads. */
export function isRunEvent(x: unknown): x is RunEvent {
  if (typeof x !== "object" || x === null) return false;
  const o: Record<string, unknown> = { ...x };
  if (typeof o.host_id !== "string" || typeof o.state !== "object" || o.state === null) return false;
  const st: Record<string, unknown> = { ...o.state };
  if (typeof st.type !== "string" || !TYPES.has(st.type)) return false;
  if (st.type === "Failed") return typeof st.data === "string";
  if (st.type !== "Done" && st.type !== "Running") return true;
  if (typeof st.data !== "object" || st.data === null) return false;
  const d: Record<string, unknown> = { ...st.data };
  if (st.type === "Running") return strOrNull(d.warning);
  return (
    (d.exit === null || (typeof d.exit === "number" && Number.isInteger(d.exit))) &&
    strOrNull(d.signal) &&
    typeof d.output === "string" &&
    typeof d.truncated === "boolean"
  );
}
const strOrNull = (x: unknown) => x === null || typeof x === "string";

const patch = (key: number, f: (r: Run) => Partial<Run>) =>
  useRuns.setState((s) => ({ runs: s.runs.map((r) => (r.key === key ? { ...r, ...f(r) } : r)) }));

function apply(key: number, ev: RunEvent) {
  // Remote output is neutralised once, as it arrives; the store never holds the raw text.
  const e: RunEvent =
    ev.state.type === "Done"
      ? { ...ev, state: { ...ev.state, data: { ...ev.state.data, output: visible(ev.state.data.output) } } }
      : ev;
  patch(key, (r) => ({
    hosts: r.hosts.map((h) =>
      h.hostId !== e.host_id
        ? h
        : { ...h, state: e.state, warning: e.state.type === "Running" ? e.state.data.warning : h.warning },
    ),
  }));
}

let seq = 0;
/** Runs `command` as typed on every host (the backend runs at most 4 at once) and shows it in the Run tab. */
export async function startRun(hostIds: readonly string[], command: string) {
  const key = ++seq;
  const labels = new Map(useHosts.getState().hosts.map((h) => [h.id, h.label]));
  const hosts = hostIds.map((id): HostRun => ({
    hostId: id,
    label: labels.get(id) ?? id,
    state: { type: "Queued" },
    warning: null,
  }));
  useRuns.setState((s) => ({
    runs: [{ key, runId: null, command, hosts, error: null }, ...s.runs].slice(0, KEEP_RUNS),
  }));
  useUi.getState().openTool("tool:run");
  const ch = new Channel<RunEvent>();
  ch.onmessage = (e: unknown) => {
    if (isRunEvent(e)) apply(key, e);
  };
  try {
    const runId = await commands.runOnHosts([...hostIds], command, ch);
    patch(key, () => ({ runId }));
  } catch (e) {
    const error = errText(e);
    patch(key, (r) => ({ error, hosts: r.hosts.map((h) => ({ ...h, state: { type: "Failed", data: error } })) }));
  }
}

export const cancelRun = (r: Run) => {
  if (r.runId) commands.cancelRun(r.runId).catch(() => {});
};

/** Drops every run whose hosts have all ended. */
export const clearFinished = () =>
  useRuns.setState((s) => ({ runs: s.runs.filter((r) => r.hosts.some((h) => !isEnded(h.state))) }));

export const rerunFailed = (r: Run) => {
  const ids = r.hosts.filter((h) => isFailed(h.state)).map((h) => h.hostId);
  if (ids.length) void startRun(ids, r.command);
};

/** Bidi overrides and isolates, and zero-width characters: they reorder or hide text. */
const hidden = (c: number) =>
  (c >= 0x200b && c <= 0x200f) || (c >= 0x202a && c <= 0x202e) || (c >= 0x2066 && c <= 0x2069);

/** Remote text made safe to show and copy: CRLF becomes LF; every other control character (escape sequences
 * included) shows as a visible `\xNN`, and bidi and zero-width characters as `\uNNNN`, instead of acting on
 * a terminal it is pasted into or reordering what is shown. */
export function visible(text: string): string {
  let out = "";
  for (const ch of text.replace(/\r\n/g, "\n")) {
    const c = ch.charCodeAt(0);
    const control = (c < 0x20 && c !== 0x09 && c !== 0x0a) || (c >= 0x7f && c <= 0x9f);
    out += control ? `\\x${c.toString(16).padStart(2, "0")}` : hidden(c) ? `\\u${c.toString(16).padStart(4, "0")}` : ch;
  }
  return out;
}

export function statusText(s: RunState): string {
  switch (s.type) {
    case "Queued":
      return "Queued";
    case "Connecting":
      return "Connecting…";
    case "Running":
      return "Running…";
    case "Done":
      return s.data.signal !== null
        ? `Ended by signal ${s.data.signal}`
        : s.data.exit !== null
          ? `Exit ${s.data.exit}`
          : "Output cut at 1 MiB";
    case "Failed":
      return s.data;
    default: {
      const never: never = s;
      return never;
    }
  }
}

/** Every host's status and output, as text for the clipboard. */
export const allText = (r: Run) =>
  [
    `$ ${visible(r.command)}`,
    ...r.hosts.map((h) => {
      const out = h.state.type === "Done" ? h.state.data.output : "";
      return `── ${visible(h.label)}: ${visible(statusText(h.state))}\n${out}`;
    }),
  ].join("\n\n");
