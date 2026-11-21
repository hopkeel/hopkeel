import { useEffect } from "react";
import { listenReencrypt } from "./members/reencrypt";
import { listenSync } from "./sync";
import { pushSyncSettings } from "./syncSettings";

/** Hands the device's sync settings to the backend (now and on change) and follows each round's and re-encryption's
 * events. Mount once. */
export function SyncHost() {
  useEffect(listenSync, []);
  useEffect(listenReencrypt, []);
  useEffect(pushSyncSettings, []);
  return null;
}
