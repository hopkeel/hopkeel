// A terminal's own actions, registered by its view: its text menu and the palette run the same ones (A-09).
export type TermActions = {
  readonly hasSelection: () => boolean;
  readonly copy: () => void;
  /** Reads the clipboard and pastes through the multi-line warning. */
  readonly paste: () => void;
  /** Pastes the terminal's own selection, through the multi-line warning too. */
  readonly pasteSelection: () => void;
  readonly selectAll: () => void;
  readonly clear: () => void;
  /** Opens the find bar. */
  readonly find: () => void;
};

const all = new Map<string, TermActions>();
export function registerTermActions(id: string, a: TermActions) {
  all.set(id, a);
  return () => void (all.get(id) === a && all.delete(id));
}
export const termActions = (id: string): TermActions | undefined => all.get(id);
