import { listen } from "@tauri-apps/api/event";
import { RECOVERY_EVENT, type RecoveryChangedEvent } from "../../bindings";
import { useHosts } from "../../state/hosts";
import { useUi } from "../../state/ui";
import { notify } from "../notify/store";

const toDevices = (focus: "devices" | "regenerate") => {
  useUi.setState({ settingsFocus: focus });
  useUi.getState().openTool("tool:settings");
};

/** Another device changed this person's recovery key (Task 15r ruling): an action item naming it, with what to do if
 * that wasn't them (A-08 text buttons). One per change. */
export function onRecoveryChanged(ev: RecoveryChangedEvent) {
  const key = `recovery-changed:${ev.key}`;
  const done = () => {
    const id = notify.find(key);
    if (id) notify.resolve(id);
  };
  notify.post({
    key,
    kind: "action",
    title: ev.message,
    source: useHosts.getState().vaults.find((v) => v.id === ev.vault_id)?.name ?? "Your vault",
    glyph: "key",
    link: { tab: "tool:settings" },
    place: "Settings › Security",
    actions: [
      { label: "Review devices", run: () => (done(), toDevices("devices")) },
      { label: "Make new key…", primary: true, dialog: true, run: () => (done(), toDevices("regenerate")) },
    ],
  });
}

const isEvent = (p: unknown): p is RecoveryChangedEvent =>
  typeof p === "object" &&
  p !== null &&
  ["key", "vault_id", "device_name", "fingerprint", "message"].every(
    (k) => typeof (p as Record<string, unknown>)[k] === "string", // why: an object, narrowed field by field here
  );

/** The app-wide recovery-changed event; returns the unlisten. */
export function listenRecovery() {
  const un = listen<unknown>(
    RECOVERY_EVENT,
    ({ payload }) => void (isEvent(payload) && onRecoveryChanged(payload)),
  ).catch(() => null);
  return () => void un.then((f) => f?.());
}
