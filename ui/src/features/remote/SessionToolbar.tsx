import { useLayoutEffect, useRef, useState, type RefObject } from "react";
import { Icon, IconButton } from "../../app/icons";
import { useSessions } from "../../state/sessions";
import { ClipboardPanel } from "./ClipboardPanel";
import { enterFullscreen, exitFullscreen } from "./fullscreen";
import { KEYS, type Remote } from "./remoteClient";
import { KeyboardToggle, KeysMenu, MoreMenu, toDisplay } from "./ToolbarMenus";

/** How far one arrow key moves the toolbar. */
const NUDGE = 24;

type Props = Readonly<{
  sessionId: string;
  title: string;
  engine: RefObject<Remote | null>;
  /** Keys typed now go to the desktop. */
  captured: boolean;
  full: boolean;
  remoteText: string;
  setRemoteText: (t: string) => void;
}>;

/** Where the toolbar sits in its strip: centred plus the dragged offset, on whole device pixels. Centring by CSS (or a
 * translate) lands an odd leftover width on half a pixel, which blurs the bar's text in WebKitGTK. */
function useWholePixels(bar: RefObject<HTMLDivElement | null>, dx: number) {
  const [at, setAt] = useState({ left: 0, top: 0 });
  useLayoutEffect(() => {
    const el = bar.current;
    const box = el?.parentElement;
    if (!el || !box) return;
    const place = () => {
      const dpr = window.devicePixelRatio || 1;
      const grid = (v: number) => Math.round(v * dpr) / dpr;
      const b = box.getBoundingClientRect();
      const room = Math.max(0, (b.width - el.offsetWidth) / 2);
      const x = room + Math.max(-room, Math.min(room, dx));
      const left = grid(b.left + x) - b.left;
      const top = grid(b.top) - b.top;
      setAt((p) => (p.left === left && p.top === top ? p : { left, top }));
    };
    place();
    const ro = new ResizeObserver(place);
    ro.observe(box);
    ro.observe(el);
    return () => ro.disconnect();
  }, [bar, dx]);
  return at;
}

/** The session toolbar floating over a remote desktop (board GuacSession): move it, Send Ctrl+Alt+Del, the keys menu,
 * the clipboard panel, full screen, more actions, and Disconnect. In full screen it is the bar that slides down from
 * the top edge, with the session's name and the keyboard control. */
export function SessionToolbar({ sessionId, title, engine, captured, full, remoteText, setRemoteText }: Props) {
  const remote = useSessions((s) => s.sessions[sessionId]?.target.remote);
  const up = useSessions((s) => s.sessions[sessionId]?.state === "up");
  const [dx, setDx] = useState(0);
  const bar = useRef<HTMLDivElement>(null);
  const drag = useRef<{ x: number; dx: number } | null>(null);
  const at = useWholePixels(bar, dx);

  /** Keeps the toolbar inside the tab: centred, plus the offset it was dragged by. */
  const move = (to: number) => {
    const el = bar.current;
    const room = el?.parentElement ? Math.max(0, (el.parentElement.clientWidth - el.offsetWidth) / 2) : 0;
    setDx(Math.max(-room, Math.min(room, to)));
  };

  return (
    <div className="rd-tools" data-full={full || undefined}>
      <div ref={bar} className="rd-bar" role="toolbar" aria-label={`${title} session`} style={at}>
        {full ? (
          <span className="rd-name">
            {title}
            {remote ? <span className="rd-dim"> · {remote.serverName}</span> : null}
          </span>
        ) : (
          <button
            type="button"
            className="ibtn rd-grip"
            aria-label="Move toolbar"
            title="Drag to move (or use the arrow keys)"
            onPointerDown={(e) => {
              e.currentTarget.setPointerCapture(e.pointerId);
              drag.current = { x: e.clientX, dx };
            }}
            onPointerMove={(e) => drag.current && move(drag.current.dx + e.clientX - drag.current.x)}
            onPointerUp={() => void (drag.current = null)}
            onKeyDown={(e) => {
              if (e.key !== "ArrowLeft" && e.key !== "ArrowRight") return;
              e.preventDefault();
              move(dx + (e.key === "ArrowLeft" ? -NUDGE : NUDGE));
            }}
          >
            <Icon name="grip" />
          </button>
        )}
        <button
          type="button"
          className="ibtn rd-chip"
          aria-label="Send Ctrl+Alt+Del"
          title="Send Ctrl+Alt+Del"
          disabled={!up}
          onClick={() => {
            engine.current?.sendKeys(KEYS.ctrlAltDel);
            toDisplay(engine);
          }}
        >
          <span aria-hidden="true">⌃⌥⌦</span>
        </button>
        <KeysMenu engine={engine} disabled={!up} />
        <span className="rd-sep" aria-hidden="true" />
        <ClipboardPanel sessionId={sessionId} engine={engine} text={remoteText} setText={setRemoteText} />
        <IconButton
          icon={full ? "fullscreenExit" : "fullscreen"}
          label={full ? "Exit full screen" : "Full screen"}
          shortcut="F11"
          disabled={!up && !full}
          onClick={() => {
            if (full) return exitFullscreen(sessionId);
            enterFullscreen(sessionId);
            toDisplay(engine);
          }}
        />
        <MoreMenu sessionId={sessionId} title={title} engine={engine} />
        {full && <KeyboardToggle sessionId={sessionId} engine={engine} captured={captured} />}
        {up && (
          <>
            <span className="rd-sep" aria-hidden="true" />
            <button
              type="button"
              className="btn btn-sm rd-disconnect"
              onClick={() => {
                engine.current?.disconnect();
                useSessions.getState().applyEvent(sessionId, {
                  type: "Closed",
                  data: { reason: "You disconnected the session.", hop: null },
                });
              }}
            >
              Disconnect
            </button>
          </>
        )}
      </div>
      {/* Full screen: touching the top edge brings the bar down. */}
      {full && <div className="rd-edge" aria-hidden="true" />}
    </div>
  );
}
