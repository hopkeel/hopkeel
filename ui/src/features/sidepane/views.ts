import type { ReactNode } from "react";
import type { RouteTarget } from "../../bindings";

export type SideViewCtx = {
  tabId: string;
  hostId: string | null;
  backendId: string | null;
  /** The tab's SSH route while its session is up; null on local tabs and while connecting. */
  route: RouteTarget | null;
  /** The local tab while its session is up (not on Windows, which has no local runner yet): extensions run their
   * rows on `backendId` there, on this computer. */
  local?: boolean;
};
export type SideView = {
  /** Namespaced: "core.files"; extensions "<ext>.<view>" (registered by `defineExtension`). */
  id: string;
  title: string;
  /** Default position in the Add view menu. */
  order: number;
  /** Display name of the extension; undefined = built in. */
  provider?: string;
  /** Unavailable views are left out of the Add view menu and are not rendered. */
  available?: (ctx: SideViewCtx) => boolean;
  /** Mono text in the region header; a component when it follows the view's own state (Files: its path). */
  subtitle?: (ctx: SideViewCtx) => ReactNode;
  render: (ctx: SideViewCtx & { maximized: boolean }) => ReactNode;
};

const registry = new Map<string, SideView>();
/** The extension contribution point: re-registering an id replaces the view. */
export const registerSideView = (v: SideView) => void registry.set(v.id, v);
/** Test seam: removes a view. */
export const unregisterSideView = (id: string) => void registry.delete(id);
export const listSideViews = () => [...registry.values()].sort((a, b) => a.order - b.order);
export const availableViews = (ctx: SideViewCtx) => listSideViews().filter((v) => v.available?.(ctx) ?? true);
