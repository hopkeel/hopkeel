import { create } from "zustand";
import { commands, type SnippetDto } from "../bindings";

type Store = { snippets: SnippetDto[]; refresh: () => Promise<void> };

export const useSnippets = create<Store>((set) => ({
  snippets: [],
  refresh: async () => {
    try {
      set({ snippets: await commands.listSnippets() });
    } catch {
      /* keeps the last list; the Snippets tab shows its own errors on save */
    }
  },
}));
