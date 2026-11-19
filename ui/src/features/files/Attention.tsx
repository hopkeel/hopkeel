import { addView, setMax, shownRegions, useMaxView, usePaneOpen, useSidePane } from "../sidepane/useSidePane";
import type { SideViewCtx } from "../sidepane/views";
import { conflictCount, FILES_VIEW, useFiles } from "./useSftp";

/** The tab's Files region is on screen: the pane is open, Files is shown, and no other view is maximized. */
export function useFilesShowing(ctx: SideViewCtx) {
  const open = usePaneOpen(ctx.tabId);
  const regions = useSidePane((s) => s.tabs[ctx.tabId]?.regions);
  const max = useMaxView(ctx);
  const shown = open && !!regions && shownRegions(regions, ctx).some((r) => r.viewId === FILES_VIEW);
  return shown && (max === null || max === FILES_VIEW);
}

/** Transfers of this tab waiting on a conflict answer (P23). */
export const useConflicts = (tabId: string) => useFiles((s) => conflictCount(s.rows, tabId));

/** Title bar, beside Views (P23): the active tab has unanswered conflicts and its Files region is not showing.
 * Clicking it shows Files, where the conflict dialog then asks. */
export function AttentionPill({ ctx }: { ctx: SideViewCtx }) {
  const n = useConflicts(ctx.tabId);
  const showing = useFilesShowing(ctx);
  const max = useMaxView(ctx);
  // P52: while Files cannot serve the focused pane (local, connecting), the pill could not open it: hidden.
  if (!n || showing || ctx.route === null) return null;
  return (
    <button
      className="attn-pill"
      onClick={() => {
        addView(ctx, FILES_VIEW);
        if (max && max !== FILES_VIEW) setMax(ctx.tabId, null);
      }}
    >
      {n === 1 ? "1 transfer needs an answer" : `${n} transfers need an answer`}
    </button>
  );
}
