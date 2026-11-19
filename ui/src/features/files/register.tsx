import { useSessions } from "../../state/sessions";
import { activateTab } from "../../state/tabs";
import { focusPane } from "../panes/panes";
import { addView, setMax, sideCtxFor } from "../sidepane/useSidePane";
import { registerSideView } from "../sidepane/views";
import { FilesView } from "./FilesView";
import { FILES_VIEW, useTabFiles } from "./useSftp";
import { remoteText } from "../../app/remoteText";

/** The region header's subtitle: the folder shown, following the view's own navigation. */
function FilesPath({ tabId }: { tabId: string }) {
  return remoteText(useTabFiles(tabId, "path") ?? "");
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
  const pane = found ?? useSessions.getState().open({ hostId }, label);
  const tabId = useSessions.getState().sessions[pane]?.tab ?? pane;
  // The side pane follows the focused pane (P1): focus the pane on that host.
  focusPane(tabId, pane);
  if (found) activateTab(tabId);
  const s = useSessions.getState().sessions[pane];
  // addView first: it creates the tab's pane state that setMax patches.
  addView(sideCtxFor(tabId, s), FILES_VIEW);
  setMax(tabId, FILES_VIEW);
}
