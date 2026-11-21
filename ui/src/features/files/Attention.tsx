import { usePaneOpen, useMaxView, useSidePane, shownRegions } from "../sidepane/useSidePane";
import type { SideViewCtx } from "../sidepane/views";
import { FILES_VIEW } from "./useSftp";

/** The tab's Files region is on screen: the pane is open, Files is shown, and no other view is maximized.
 * A transfer conflict asks only then; otherwise it waits in the notification panel (features/notify/sources.ts). */
export function useFilesShowing(ctx: SideViewCtx) {
  const open = usePaneOpen(ctx.tabId);
  const regions = useSidePane((s) => s.tabs[ctx.tabId]?.regions);
  const max = useMaxView(ctx);
  const shown = open && !!regions && shownRegions(regions, ctx).some((r) => r.viewId === FILES_VIEW);
  return shown && (max === null || max === FILES_VIEW);
}
