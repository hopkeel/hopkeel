import { focusPane, routePaneOf } from "../panes/panes";
import { addView, setMax, sideCtxFor } from "../sidepane/useSidePane";
import { setFiles } from "../files/useSftp";
import { hasTab, useSessions } from "../../state/sessions";
import { activateTab } from "../../state/tabs";
import { openVault } from "../vaults/store";
import { openResolve } from "../vaults/conflicts/store";
import { openExtensionSettings, requestEditor, setActive, useUi } from "../../state/ui";

/** Where a notification's body takes you. On the Hosts tab, `section: "host:<id>"` is that host's editor. A vault link
 * opens the Vault tab on that vault and section; Activity outlines and focuses `change`. */
export type DeepLink = {
  tab?: string;
  pane?: string;
  view?: string;
  path?: string;
  section?: string;
  settings?: string[];
  vault?: {
    id: string;
    section: "overview" | "changes" | "activity" | "members" | "settings";
    change?: string;
  };
  /** A vault's conflicts: the Resolve conflict flyover on the first file waiting. */
  conflict?: { vault: string };
};

export function openDeepLink(l: DeepLink) {
  const { tab } = l;
  if (tab?.startsWith("tool:")) useUi.getState().openTool(tab);
  else if (tab && hasTab(useSessions.getState().sessions, tab)) {
    activateTab(tab);
    if (l.pane) focusPane(tab, l.pane, true);
    if (l.view) {
      const sid = routePaneOf(tab) ?? tab;
      addView(sideCtxFor(tab, useSessions.getState().sessions[sid]), l.view);
      setMax(tab, null);
    }
    if (l.path) setFiles(tab, { path: l.path });
  } else if (l.conflict) void openResolve(l.conflict.vault);
  else if (l.vault) openVault(l.vault.id, l.vault.section, l.vault.change);
  else if (tab === "hosts") setActive("hosts");
  if (tab === "hosts" && l.section?.startsWith("host:"))
    requestEditor({ kind: "host", id: l.section.slice(5), folder: [] });
  const [page, id] = l.settings ?? [];
  if (page === "extensions") openExtensionSettings(id ?? null);
  else if (page) useUi.getState().openTool("tool:settings");
}
