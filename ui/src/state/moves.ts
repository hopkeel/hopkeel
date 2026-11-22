import { create } from "zustand";
import { commands, type HostSummary, type PendingMoveDto } from "../bindings";

/**
 * Moves between vaults that haven't finished (owner R3): those whose copy waits to be sent (their originals show
 * "Moving to <vault>") and those the person must settle (the footer). Loaded whenever the vault list changes.
 */
export const useMoves = create<{ moves: readonly PendingMoveDto[]; load: () => Promise<void> }>((set) => ({
  moves: [],
  load: async () => {
    // Any failure (locked, a vault busy) lists none; the next change of the vault list asks again.
    const ms = await Promise.resolve()
      .then(() => commands.pendingMoves(null))
      .catch(() => []);
    set({ moves: ms ?? [] });
  },
}));

/** A move whose copy waits to be sent: its originals are on their way out. */
export const waitingMove = (m: PendingMoveDto) => !!m.change && !m.stuck;

/** Whether host `h` (of vault `vault`, the vault in view) is among the originals of waiting move `m`. */
export const movesHost = (m: PendingMoveDto, h: Pick<HostSummary, "id" | "folder">, vault: string | null) =>
  m.from === vault && (m.hosts.includes(h.id) || m.folders.some((f) => f.every((seg, i) => h.folder[i] === seg)));
