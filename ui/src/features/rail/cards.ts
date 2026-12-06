import type { ReactNode } from "react";
import type { GuacConnection, GuacServer, HostSummary } from "../../bindings";
import type { Session } from "../../state/sessions";

/** `remote`: the Guacamole connection the Hosts list is on (M3b G8); its cards show only for it. */
export type RailCardCtx = {
  host: HostSummary | null;
  session?: Session;
  remote?: { server: GuacServer; c: GuacConnection; view: string | null } | null;
};
export type RailCard = {
  /** Namespaced: "core.host"; extensions "<ext>.<card>" (registered by `defineExtension`). */
  id: string;
  title: string;
  /** Default position. */
  order: number;
  /** Shows for a remote desktop connection (`ctx.remote`). Every other card is about a saved host or its SSH session
   * (extensions run over SSH), so it never shows for one. */
  forRemote?: boolean;
  /** Display name of the extension; undefined = built in. */
  provider?: string;
  defaultCollapsed?: boolean;
  /** Hidden until the user shows it (Cards… or Settings › Extensions). */
  defaultHidden?: boolean;
  /** Short text in the header, shown even when collapsed. A node (an extension's ask prompt) shows beside the
   * header only while the card is collapsed or has no body. */
  summary?: (ctx: RailCardCtx) => ReactNode;
  /** The text summary's colour when it is a warning (the disk card past its warn level, P105); plain otherwise. */
  summaryTone?: (ctx: RailCardCtx) => "warn" | "danger" | null;
  /** Show the summary only while collapsed (it repeats a body row). */
  summaryWhenCollapsed?: boolean;
  /** Returning null hides the card, unless it has a summary: then it shows as its header alone. */
  render: (ctx: RailCardCtx) => ReactNode | null;
};

const registry = new Map<string, RailCard>();
/** The extension contribution point: re-registering an id replaces the card. */
export const registerRailCard = (c: RailCard) => void registry.set(c.id, c);
/** Test seam: removes a card. */
export const unregisterRailCard = (id: string) => void registry.delete(id);
export const listRailCards = () => [...registry.values()].sort((a, b) => a.order - b.order);
