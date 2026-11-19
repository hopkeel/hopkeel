import { useEffect } from "react";
import { useHosts } from "../../state/hosts";
import { PublicBindConfirm } from "./PublicBindConfirm";
import { listenTunnels, useTunnels } from "./store";

/** Keeps the tunnel list current (run events, host changes) and owns the public-bind confirmation. Mount once. */
export function TunnelHost() {
  useEffect(listenTunnels, []);
  useEffect(() => {
    void useTunnels.getState().refresh();
    // A host or folder moved or deleted changes which tunnels apply where.
    return useHosts.subscribe((s, prev) => void (s.hosts !== prev.hosts && useTunnels.getState().refresh()));
  }, []);
  return <PublicBindConfirm />;
}
