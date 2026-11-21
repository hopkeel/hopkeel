import { useEffect } from "react";
import { listenSync } from "./sync";
import { pushSyncSettings } from "./syncSettings";

/** Hands the device's sync settings to the backend (now and on change) and follows each round's event. Mount once. */
export function SyncHost() {
  useEffect(listenSync, []);
  useEffect(pushSyncSettings, []);
  return null;
}
