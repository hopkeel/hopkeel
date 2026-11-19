import { useSessions } from "../../state/sessions";
import { activateTab } from "../../state/tabs";
import { addView, setMax, sideCtxFor } from "../sidepane/useSidePane";
import { registerSideView } from "../sidepane/views";
import { FilesView } from "./FilesView";
import { useTabFiles } from "./useSftp";

export const FILES_VIEW = "core.files";

/** The region header's subtitle: the folder shown, following the view's own navigation. */
function FilesPath({ tabId }: { tabId: string }) {
  return useTabFiles(tabId, "path");
}

registerSideView({
  id: FILES_VIEW,
  title: "Files",
  order: 10,
  available: (ctx) => ctx.route !== null,
  subtitle: (ctx) => <FilesPath tabId={ctx.tabId} />,
  render: (ctx) => <FilesView {...ctx} />,
});

/** Browse files (ruling 15): opens or focuses the host's tab, with Files maximized in its side pane. */
export function browseFiles(hostId: string, label?: string) {
  const sessions = useSessions.getState().sessions;
  const found = Object.keys(sessions).find(
    (id) => sessions[id]?.target.hostId === hostId && !sessions[id]?.target.local,
  );
  const tabId = found ?? useSessions.getState().open({ hostId }, label);
  if (found) activateTab(found);
  const s = useSessions.getState().sessions[tabId];
  // addView first: it creates the tab's pane state that setMax patches.
  addView(sideCtxFor(tabId, s), FILES_VIEW);
  setMax(tabId, FILES_VIEW);
}
