import { create } from "zustand";
import { commands, type SnippetDto } from "../../bindings";
import { useSessions } from "../../state/sessions";
import { useUi } from "../../state/ui";
import { fillTemplate, parseTemplate } from "./template";

/** A snippet waiting for the user to fill its variables before it is written to `backendId`. */
export const useFill = create<{ pending: { snippet: SnippetDto; backendId: string } | null }>(() => ({
  pending: null,
}));

/** The active tab's backend session id, when that tab is a connected terminal. */
export const activeBackendId = () => {
  const s = useSessions.getState().sessions[useUi.getState().active];
  return s?.state === "up" ? s.backendId : null;
};

export const writeText = (backendId: string, text: string) =>
  commands.sessionWrite(backendId, Array.from(new TextEncoder().encode(text))).catch(() => {});

/** Writes the filled body as is: without a trailing newline the user presses Enter. */
export function runSnippet(snippet: SnippetDto, backendId: string, onlyDefaults = false) {
  const { vars } = parseTemplate(snippet.body);
  if (vars.length && !(onlyDefaults && vars.every((v) => v.def !== null)))
    return void useFill.setState({ pending: { snippet, backendId } });
  void writeText(backendId, fillTemplate(snippet.body, {}));
}

/** Palette entry: disabled with a reason when the active tab is not a connected terminal. */
export const runInActive = (snippet: SnippetDto) => {
  const id = activeBackendId();
  if (id) runSnippet(snippet, id);
};

/** A host's startup snippet, filled with defaults; a variable without a default asks. A missing snippet is skipped. */
export async function runStartup(snippetId: string, backendId: string) {
  const s = (await commands.listSnippets().catch(() => [])).find((x) => x.id === snippetId);
  if (s) runSnippet(s, backendId, true);
}
