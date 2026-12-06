import type { RefObject } from "react";
import { useSessions } from "../../state/sessions";
import { RELEASE_CHORD } from "./capture";
import type { Remote } from "./remoteClient";
import { useRemote } from "./store";
import { KeyboardToggle } from "./ToolbarMenus";

/** The host of a server address, for "Connected via …". */
const hostOf = (url: string | undefined) => {
  try {
    return url ? new URL(url).host : null;
  } catch {
    return null;
  }
};

/** The strip under a connected remote desktop (board GuacSession): where it is connected, the desktop's size and how it
 * is shown, and the keyboard's state with its control. Round trip and recording are left out: nothing measures or
 * reports them yet. */
export function StatusStrip({
  sessionId,
  up,
  engine,
  captured,
  desk,
  scaled,
}: Readonly<{
  sessionId: string;
  /** Connected: until then the strip holds its place and says nothing. */
  up: boolean;
  engine: RefObject<Remote | null>;
  captured: boolean;
  desk: { width: number; height: number };
  /** The desktop is drawn bigger or smaller than its own pixels. */
  scaled: boolean;
}>) {
  const remote = useSessions((s) => s.sessions[sessionId]?.target.remote);
  const url = useRemote((s) => s.servers.find((x) => x.id === remote?.serverId)?.url);
  const via = hostOf(url) ?? remote?.serverName;
  if (!up) return <div className="rd-strip" />;
  return (
    <div className="rd-strip">
      <span>
        <span className="rd-strip-dot" aria-hidden="true" />
        Connected via {via}
      </span>
      {desk.width > 0 && (
        <span>
          {desk.width} × {desk.height}
          {scaled ? ", scaled to fit" : ""}
        </span>
      )}
      <span className="rd-strip-keys">
        {captured ? `Keyboard: captured · ${RELEASE_CHORD} releases` : "Keyboard: with Hopkeel"}
      </span>
      <KeyboardToggle sessionId={sessionId} engine={engine} captured={captured} />
    </div>
  );
}
