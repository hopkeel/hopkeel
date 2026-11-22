import { create } from "zustand";
import { commands, type RunOnConnectDto, type SnippetDto } from "../../bindings";
import { toAppError } from "../../app/guards";
import { useSessions } from "../../state/sessions";
import { focusedOf } from "../panes/panes";
import { useUi } from "../../state/ui";
import { fillTemplate, parseTemplate } from "./template";

/** Snippets waiting for the user to fill their variables before each is written to its `backendId`; the first is shown. */
export const useFill = create<{ pending: { snippet: SnippetDto; backendId: string }[] }>(() => ({
  pending: [],
}));

/** The active tab's focused pane's backend session id, when that pane is a connected terminal. */
export const activeBackendId = () => {
  const s = useSessions.getState().sessions[focusedOf(useUi.getState().active) ?? ""];
  return s?.state === "up" ? s.backendId : null;
};

export const writeText = (backendId: string, text: string) =>
  commands.sessionWrite(backendId, Array.from(new TextEncoder().encode(text))).catch(() => {});

/** Writes the filled body as is: without a trailing newline the user presses Enter. */
export function runSnippet(snippet: SnippetDto, backendId: string) {
  const { vars } = parseTemplate(snippet.body);
  if (vars.length) return void useFill.setState((f) => ({ pending: [...f.pending, { snippet, backendId }] }));
  void writeText(backendId, fillTemplate(snippet.body, {}));
}

/** Palette entry: disabled with a reason when the active tab is not a connected terminal. */
export const runInActive = (snippet: SnippetDto) => {
  const id = activeBackendId();
  if (id) runSnippet(snippet, id);
};

/** Run on connect snippets waiting in their pane for the blanks (StartupAsk), by the pane's session id. */
export type StartupAskEntry = {
  hostId: string;
  backendId: string;
  /** Exactly what the backend judged: shown, filled and typed as is. */
  run: RunOnConnectDto;
};
export const useStartupAsk = create<{ asks: Readonly<Record<string, StartupAskEntry>> }>(() => ({ asks: {} }));

/** Whether session `id` has a Run on connect waiting on its card. */
export const asking = (id: string) => id in useStartupAsk.getState().asks;

/** Drops session `id`'s ask: Skip, Run, or its attempt ended. */
export const dropAsk = (id: string) =>
  useStartupAsk.setState((s) => {
    if (!(id in s.asks)) return s;
    const { [id]: _gone, ...asks } = s.asks;
    return { asks };
  });

/**
 * A host's Run on connect, as the backend judged it: run at once when it is the user's own (or the personal vault's)
 * and has no blank; otherwise it asks first on a card in session `sessionId`'s pane (blanks to fill, and for a
 * teammate's snippet who set it and the full command). Nothing runs when the check fails (it says why), or when `live`
 * says the attempt ended meanwhile.
 */
export async function runStartup(
  hostId: string,
  backendId: string,
  sessionId: string,
  live: () => boolean = () => true,
) {
  let run: RunOnConnectDto | null;
  try {
    run = await commands.runOnConnect(hostId);
  } catch (e) {
    if (live())
      useSessions
        .getState()
        .applyEvent(sessionId, { type: "Warning", data: `Run on connect didn't run: ${toAppError(e).message}` });
    return;
  }
  if (!run || !live()) return;
  if (run.ask || parseTemplate(run.body).vars.some((v) => v.def === null)) {
    const entry = { hostId, backendId, run };
    return void useStartupAsk.setState((a) => ({ asks: { ...a.asks, [sessionId]: entry } }));
  }
  await writeText(backendId, fillTemplate(run.body, {}));
}
