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
export function runSnippet(snippet: SnippetDto, backendId: string, onlyDefaults = false) {
  const { vars } = parseTemplate(snippet.body);
  if (vars.length && !(onlyDefaults && vars.every((v) => v.def !== null)))
    return void useFill.setState((f) => ({ pending: [...f.pending, { snippet, backendId }] }));
  void writeText(backendId, fillTemplate(snippet.body, {}));
}

/** Palette entry: disabled with a reason when the active tab is not a connected terminal. */
export const runInActive = (snippet: SnippetDto) => {
  const id = activeBackendId();
  if (id) runSnippet(snippet, id);
};

/**
 * A host's startup snippet, filled with defaults; a variable without a default asks. A missing snippet is skipped,
 * and so is the result when `live` says the attempt ended while the list was loading.
 */
export async function runStartup(snippetId: string, backendId: string, live: () => boolean = () => true) {
  const s = (await commands.listSnippets().catch(() => [])).find((x) => x.id === snippetId);
  if (s && live()) runSnippet(s, backendId, true);
}
