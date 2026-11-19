// The built-in "This device" host: this machine's OS and default shell, and opening its terminal. Never in the vault.
import { create } from "zustand";
import { commands, type LocalInfo } from "../../bindings";
import { LOCAL_TITLE, useSessions, type Session } from "../../state/sessions";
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
  const id = newTab ? undefined : tabOrder(sessions).find((k) => isLocal(sessions[k]));
  if (!id) return open({ local: true }, LOCAL_TITLE);
  setActive(id);
  const state = sessions[id]?.state;
  if (state === "idle" || state === "closed") reconnect(id);
  return id;
}

/** Settings › General, scrolled to Local terminal. */
export function openLocalSettings() {
  useUi.setState({ settingsFocus: "local" });
  useUi.getState().openTool("tool:settings");
}
