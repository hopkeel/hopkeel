import { useEffect } from "react";
import { LinkHost } from "../links/LinkHost";
import { JoinHost } from "./join/JoinHost";
import { ReadyToSend } from "./ReadyToSend";
import { listenReencrypt } from "./members/reencrypt";
import { listenSync } from "./sync";
import { listenRecovery } from "../settings/recoveryNotice";
import { pushSyncSettings } from "./syncSettings";

/** Hands the device's sync settings to the backend (now and on change), follows each round's and re-encryption's
 * events, and hosts what vault events and `hopkeel://` links ask (join requests, the connect confirm). Mount once,
 * while unlocked. */
export function SyncHost() {
  useEffect(listenSync, []);
  useEffect(listenReencrypt, []);
  useEffect(listenRecovery, []);
  useEffect(pushSyncSettings, []);
  return (
    <>
      <JoinHost />
      <LinkHost />
      <ReadyToSend />
    </>
  );
}
