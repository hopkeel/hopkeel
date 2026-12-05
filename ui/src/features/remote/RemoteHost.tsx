import { useEffect } from "react";
import { watchRemote } from "./store";

/** Remote desktop servers and their sign-in (M3b): loaded once unlocked, followed while the shell is up. */
export function RemoteHost() {
  useEffect(watchRemote, []);
  return null;
}
