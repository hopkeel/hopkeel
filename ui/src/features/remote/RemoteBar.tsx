import { Menu } from "@base-ui/react/menu";
import type { RefObject } from "react";
import { Icon } from "../../app/icons";
import { useMenu } from "../../app/menus";
import { useSessions } from "../../state/sessions";
import { KEYS, type KeyCombo, type Remote } from "./remoteClient";
import { captureOf, mutedOf, setCapture, setMuted, useRemoteTabs } from "./tabState";
import { protocolLabel } from "./words";

const SEND: readonly [KeyCombo, string][] = [
  ["ctrlAltDel", "Ctrl+Alt+Del"],
  ["windows", "Windows key"],
  ["altTab", "Alt+Tab"],
  ["printScreen", "Print Screen"],
];

/** The thin bar above a remote desktop: where it is, Send keys, and the ⋯ menu (capture, sound, reconnect). */
export function RemoteBar({
  sessionId,
  title,
  engine,
}: Readonly<{ sessionId: string; title: string; engine: RefObject<Remote | null> }>) {
  const remote = useSessions((s) => s.sessions[sessionId]?.target.remote);
  const state = useSessions((s) => s.sessions[sessionId]?.state);
  const capture = useRemoteTabs((s) => captureOf(s, sessionId));
  const muted = useRemoteTabs((s) => mutedOf(s, sessionId));
  const send = useMenu();
  const more = useMenu();
  const up = state === "up";
  // Back to the display once a menu item has acted, so typing goes on where it was.
  const toDisplay = () => requestAnimationFrame(() => engine.current?.stage.focus());
  return (
    <div className="rd-bar" role="toolbar" aria-label={`${title} controls`}>
      <span className="rd-where">
        {remote ? `${protocolLabel(remote.protocol)} · ${remote.serverName}` : null}
        {muted && <span className="rd-tag">Muted</span>}
      </span>
      <Menu.Root {...send.root}>
        <Menu.Trigger className="btn btn-sm rd-send" disabled={!up}>
          Send keys
          <Icon name="chevronDown" />
        </Menu.Trigger>
        <Menu.Portal>
          <Menu.Positioner className="menu-pos" side="bottom" align="end" sideOffset={4} collisionPadding={4}>
            <Menu.Popup
              className="menu"
              finalFocus={() => (send.finalFocus() ? (engine.current?.stage ?? true) : false)}
            >
              {SEND.map(([k, label]) => (
                <Menu.Item key={k} className="menu-item" onClick={() => engine.current?.sendKeys(KEYS[k])}>
                  {label}
                </Menu.Item>
              ))}
            </Menu.Popup>
          </Menu.Positioner>
        </Menu.Portal>
      </Menu.Root>
      <Menu.Root {...more.root}>
        <Menu.Trigger className="ibtn" aria-label={`More actions for ${title}`} title="More actions">
          <Icon name="more" />
        </Menu.Trigger>
        <Menu.Portal>
          <Menu.Positioner className="menu-pos" side="bottom" align="end" sideOffset={4} collisionPadding={4}>
            <Menu.Popup className="menu" finalFocus={more.finalFocus}>
              <Menu.CheckboxItem
                className="menu-item lb-check"
                checked={capture}
                onCheckedChange={(on: boolean) => {
                  setCapture(sessionId, on);
                  toDisplay();
                }}
              >
                <Check />
                Capture keyboard
              </Menu.CheckboxItem>
              <Menu.CheckboxItem
                className="menu-item lb-check"
                checked={muted}
                onCheckedChange={(on: boolean) => setMuted(sessionId, on)}
              >
                <Check />
                Mute sound
              </Menu.CheckboxItem>
              <Menu.Separator className="menu-sep" />
              <Menu.Item className="menu-item" onClick={() => useSessions.getState().reconnect(sessionId)}>
                Reconnect
              </Menu.Item>
              {up && (
                <Menu.Item
                  className="menu-item danger"
                  onClick={() => {
                    engine.current?.disconnect();
                    useSessions.getState().applyEvent(sessionId, {
                      type: "Closed",
                      data: { reason: "You disconnected the session.", hop: null },
                    });
                  }}
                >
                  Disconnect
                </Menu.Item>
              )}
            </Menu.Popup>
          </Menu.Positioner>
        </Menu.Portal>
      </Menu.Root>
    </div>
  );
}

const Check = () => (
  <span className="vm-check" aria-hidden="true">
    <Menu.CheckboxItemIndicator>
      <Icon name="check" />
    </Menu.CheckboxItemIndicator>
  </span>
);
