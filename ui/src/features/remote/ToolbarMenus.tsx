// The session toolbar's menus and its keyboard control (board GuacSession, M3b G7).
import { Menu } from "@base-ui/react/menu";
import type { RefObject } from "react";
import { Icon } from "../../app/icons";
import { MenuIcon } from "../../app/ItemMenu";
import { useMenu } from "../../app/menus";
import { MENU_ICON } from "../../app/menuIcons";
import { useSessions } from "../../state/sessions";
import { KEYS, type KeyCombo, type Remote } from "./remoteClient";
import { captureOf, mutedOf, setCapture, setMuted, useRemoteTabs } from "./tabState";

const SEND: readonly [KeyCombo, string][] = [
  ["ctrlAltDel", "Ctrl+Alt+Del"],
  ["windows", "Windows key"],
  ["altTab", "Alt+Tab"],
  ["printScreen", "Print Screen"],
];

type EngineRef = RefObject<Remote | null>;
/** Back to the display once an action is done, so typing goes on where it was. */
export const toDisplay = (engine: EngineRef) => requestAnimationFrame(() => engine.current?.stage.focus());

/** The keys the keyboard can't type here: the keyboard icon's menu. */
export function KeysMenu({ engine, disabled }: Readonly<{ engine: EngineRef; disabled: boolean }>) {
  const keys = useMenu();
  return (
    <Menu.Root {...keys.root}>
      <Menu.Trigger className="ibtn rd-menu-btn" aria-label="Send keys" title="Send keys" disabled={disabled}>
        <Icon name="keyboard" />
        <Icon name="chevronDown" className="rd-chev" />
      </Menu.Trigger>
      <Menu.Portal>
        <Menu.Positioner className="menu-pos" side="bottom" align="start" sideOffset={6} collisionPadding={4}>
          <Menu.Popup className="menu" finalFocus={() => (keys.finalFocus() ? (engine.current?.stage ?? true) : false)}>
            {SEND.map(([k, label]) => (
              <Menu.Item key={k} className="menu-item" onClick={() => engine.current?.sendKeys(KEYS[k])}>
                {label}
              </Menu.Item>
            ))}
          </Menu.Popup>
        </Menu.Positioner>
      </Menu.Portal>
    </Menu.Root>
  );
}

/** Capture keyboard, Mute sound and Reconnect (the board has no place for them; A-09 needs one besides the tab menu). */
export function MoreMenu({
  sessionId,
  title,
  engine,
}: Readonly<{ sessionId: string; title: string; engine: EngineRef }>) {
  const capture = useRemoteTabs((s) => captureOf(s, sessionId));
  const muted = useRemoteTabs((s) => mutedOf(s, sessionId));
  const more = useMenu();
  return (
    <Menu.Root {...more.root}>
      <Menu.Trigger className="ibtn" aria-label={`More actions for ${title}`} title="More actions">
        <Icon name="more" />
      </Menu.Trigger>
      <Menu.Portal>
        <Menu.Positioner className="menu-pos" side="bottom" align="end" sideOffset={6} collisionPadding={4}>
          <Menu.Popup className="menu" finalFocus={more.finalFocus}>
            <Menu.CheckboxItem
              className="menu-item lb-check"
              checked={capture}
              onCheckedChange={(on: boolean) => {
                setCapture(sessionId, on);
                if (on) toDisplay(engine);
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
              <MenuIcon name={MENU_ICON.retry} />
              Reconnect
            </Menu.Item>
          </Menu.Popup>
        </Menu.Positioner>
      </Menu.Portal>
    </Menu.Root>
  );
}

/** "Release keyboard" / "Capture keyboard": the same as Esc Esc, and the way back in. Esc Esc lands focus here. */
export function KeyboardToggle({
  sessionId,
  engine,
  captured,
}: Readonly<{ sessionId: string; engine: EngineRef; captured: boolean }>) {
  return (
    <button
      type="button"
      className="btn btn-sm rd-keys"
      data-release-target=""
      // A click must not take focus from the display first: it would read as already released.
      onMouseDown={(e) => e.preventDefault()}
      onClick={() => {
        if (captured) {
          engine.current?.releaseKeys();
          engine.current?.stage.blur();
          return;
        }
        setCapture(sessionId, true);
        engine.current?.stage.focus();
      }}
    >
      {captured ? "Release keyboard" : "Capture keyboard"}
    </button>
  );
}

const Check = () => (
  <span className="vm-check" aria-hidden="true">
    <Menu.CheckboxItemIndicator>
      <Icon name="check" />
    </Menu.CheckboxItemIndicator>
  </span>
);
