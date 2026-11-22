import { create } from "zustand";
import { commands, type SnippetDto } from "../../bindings";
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
export const useStartupAsk = create<{ asks: Readonly<Record<string, { snippet: SnippetDto; backendId: string }>> }>(
  () => ({ asks: {} }),
);

/** Drops session `id`'s ask: Skip, Run, or its attempt ended. */
export const dropAsk = (id: string) =>
  useStartupAsk.setState((s) => {
    if (!(id in s.asks)) return s;
    const { [id]: _gone, ...asks } = s.asks;
    return { asks };
  });

/**
 * A host's Run on connect snippet, filled with defaults; one with a blank (a variable without a default) asks first in
 * session `sessionId`'s pane. A missing snippet is skipped, and so is the result when `live` says the attempt ended
 * while the list was loading.
 */
export async function runStartup(
  snippetId: string,
  backendId: string,
  sessionId: string,
  live: () => boolean = () => true,
) {
  const s = (await commands.listSnippets().catch(() => [])).find((x) => x.id === snippetId);
  if (!s || !live()) return;
  if (parseTemplate(s.body).vars.some((v) => v.def === null))
    return void useStartupAsk.setState((a) => ({ asks: { ...a.asks, [sessionId]: { snippet: s, backendId } } }));
  await writeText(backendId, fillTemplate(s.body, {}));
}
