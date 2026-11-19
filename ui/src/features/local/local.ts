// The built-in "This device" host: this machine's OS and default shell, and opening its terminal. Never in the vault.
import { create } from "zustand";
import { commands, type LocalInfo } from "../../bindings";
import { LOCAL_TITLE, tabSessions, useSessions, type Session } from "../../state/sessions";
import { focusPane } from "../panes/panes";
import { tabOrder } from "../../state/tabs";
import { setActive, useUi } from "../../state/ui";

export const useLocalInfo = create<{ info: LocalInfo | null }>(() => ({ info: null }));

let asked = false;
/** Fetches this device's details once per app run (the backend detects them once); after a failure, the next call
 * (the next mount of the Shell or of the This device row) asks again. */
export function loadLocalInfo() {
  if (asked || useLocalInfo.getState().info) return;
  asked = true;
  commands.localInfo().then(
    (info) => useLocalInfo.setState({ info }),
    () => {
      asked = false;
    },
  );
}

export const isLocal = (s: Pick<Session, "target"> | undefined) => s?.target.local === true;

/**
 * Open: shows the local tab if there is one (starting it again when it is idle or ended), else opens one.
 * Open in new tab (`newTab`): always a new tab, so several local shells can run side by side.
 */
export function openLocal(newTab = false) {
  const { sessions, open, reconnect } = useSessions.getState();
  // A local shell may be any pane of a split tab: show its tab, focused on that pane.
  const id = newTab
    ? undefined
    : tabOrder(sessions)
        .flatMap((t) => tabSessions(sessions, t))
        .find((k) => isLocal(sessions[k]));
  if (!id) return open({ local: true }, LOCAL_TITLE);
  const tab = sessions[id]?.tab ?? id;
  focusPane(tab, id);
  setActive(tab);
  const state = sessions[id]?.state;
  if (state === "idle" || state === "closed") reconnect(id);
  return tab;
}

/** Settings › General, scrolled to Local terminal. */
export function openLocalSettings() {
  useUi.setState({ settingsFocus: "local" });
  useUi.getState().openTool("tool:settings");
}
