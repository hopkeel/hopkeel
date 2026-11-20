// The paste warning (Task T, P121): text with a line break or another control character could run as it lands, so
// it asks first. Every paste into a terminal (keyboard, right-click, the menu, a broadcast) comes through
// `requestPaste`, which asks at most once.
import { create } from "zustand";
import { envTag } from "../../app/tabInfo";
import { visible } from "../../app/remoteText";
import { useHosts } from "../../state/hosts";
import { useSessions } from "../../state/sessions";
import { setSetting, useSettings } from "../../state/tabs";
import { otherTargets, pasteTo } from "../panes/panes";

/** A paste waiting for an answer: who it goes to and what to say. The text itself is held outside the store (SEC-01). */
export type PasteAsk = {
  /** Bumped per ask, so a replaced ask's dialog remounts. */
  readonly id: number;
  readonly from: string;
  readonly n: number;
  /** The source pane's title (its host's label). */
  readonly label: string;
  /** The source's saved host, which "Don't ask again" remembers; null for quick and local sessions. */
  readonly hostId: string | null;
  /** A target host is tagged PROD: no opt-out, and the dialog says so. */
  readonly prod: boolean;
  /** How many panes the paste reaches (more than one while broadcasting). */
  readonly panes: number;
};

export const usePasteAsk = create<{ ask: PasteAsk | null }>(() => ({ ask: null }));
let pending = "";
// The panes the ask named: the answer pastes into these (those still up), never into one that came up meanwhile.
let pendingTo: readonly string[] = [];
let asks = 0;

const lines = (text: string) => text.split(/\r\n|\r|\n/);
/** Lines in `text`; a trailing line break ends the last line rather than starting another. */
export function pasteLines(text: string): number {
  const l = lines(text);
  return l.length > 1 && l[l.length - 1] === "" ? l.length - 1 : l.length;
}

const CAP = 300;
/** One line as shown: control characters visible, cut at 300 characters (code points) with an ellipsis. */
const shown = (line: string) => {
  const cps = [...visible(line)];
  return cps.length > CAP ? `${cps.slice(0, CAP).join("")}…` : cps.join("");
};
/** The pending paste for its dialog: the first five lines, then how many more, every control character visible; a
 * trailing line break shows as ⏎, since it runs the last line as it lands. */
export function pastePreview(): string {
  const n = pasteLines(pending);
  const head = lines(pending).slice(0, Math.min(n, 5)).map(shown);
  const out = n > 5 ? [...head, `… ${n - 5} more`] : head;
  const runs = /[\r\n]$/.test(pending) && out.length > 0;
  return runs ? `${out.join("\n")} ⏎` : out.join("\n");
}

// A line break, any other C0 control but Tab, DEL, or a C1 control (P121; U+009B is a one-byte CSI): ^O runs the
// line in readline, an embedded ESC[201~ ends bracketed paste early, ESC starts a key sequence. Such text asks first,
// even on one line.
// oxlint-disable-next-line no-control-regex -- matching control characters is the point
const RUNS = /[\x00-\x08\x0a-\x1f\x7f-\x9f]/;

/** Pastes `text` into `from` (and its broadcast targets), asking first when it holds a line break. */
export function requestPaste(from: string, text: string) {
  const { sessions } = useSessions.getState();
  // A terminal that is not up drops input: no ask, and no broadcast to panes the user isn't looking at.
  if (!text || sessions[from]?.state !== "up") return;
  const { hosts } = useHosts.getState();
  const hostOf = (id: string) => hosts.find((h) => h.id === sessions[id]?.hostId);
  const targets = [from, ...otherTargets(from)];
  const prod = targets.some((t) => envTag(hostOf(t)?.tags ?? []) === "PROD");
  const { pasteAsk, pasteSkip } = useSettings.getState();
  const optedOut = targets.every((t) => pasteSkip.includes(hostOf(t)?.id ?? ""));
  if (!RUNS.test(text) || (!prod && (!pasteAsk || optedOut))) return pasteTo(targets, text);
  pending = text;
  pendingTo = targets;
  usePasteAsk.setState({
    ask: {
      id: ++asks,
      from,
      n: pasteLines(text),
      label: sessions[from]?.title ?? "",
      hostId: hostOf(from)?.id ?? null,
      prod,
      panes: targets.length,
    },
  });
}

/** The dialog's answer: paste or not, and whether to stop asking for the source's host. */
export function answerPaste(paste: boolean, remember: boolean) {
  const { ask } = usePasteAsk.getState();
  const text = pending;
  const to = pendingTo;
  pending = "";
  pendingTo = [];
  usePasteAsk.setState({ ask: null });
  if (!ask || !paste) return;
  const skip = useSettings.getState().pasteSkip;
  if (remember && ask.hostId && !skip.includes(ask.hostId)) setSetting({ pasteSkip: [...skip, ask.hostId] });
  pasteTo(to, text);
}

// The source pane went (pane or tab closed, lock): its ask goes too, and the held text with it.
useSessions.subscribe((st) => {
  const { ask } = usePasteAsk.getState();
  if (ask && !(ask.from in st.sessions)) answerPaste(false, false);
});
