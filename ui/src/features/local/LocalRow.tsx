import { Menu } from "@base-ui/react/menu";
import { useEffect, useRef, useState, type KeyboardEvent, type MouseEvent } from "react";
import { claimMenu, menuReplaced, releaseMenu, viaBackdrop } from "../../app/menus";
import { STATUS_LABEL } from "../../app/tabInfo";
import { LOCAL_TITLE, useSessions } from "../../state/sessions";
import { osGlyph, osName } from "../os/osGlyph";
import { OsMark } from "../os/OsGlyph";
import { loadLocalInfo, openLocal, openLocalSettings, useLocalInfo } from "./local";
import { Icon } from "../../app/icons";

/** What the Route column says for this device. */
export const LOCAL_ROUTE = "local";

type Props = {
  view: "list" | "grid";
  tabIndex: number;
  rowRef: (el: HTMLElement | null) => void;
  /** Down/Right and End leave the row for the host rows below it. */
  onNavigate: (to: "first" | "last") => void;
};

/** The badge a host row would carry: up if any local tab is up, else connecting if one is starting. */
const useLocalState = () =>
  useSessions((s) => {
    const local = Object.values(s.sessions).filter((x) => x.target.local);
    return local.some((x) => x.state === "up")
      ? ("up" as const)
      : local.some((x) => x.state === "connecting")
        ? ("connecting" as const)
        : undefined;
  });

/**
 * The built-in "This device" row, fixed above the hosts. Drawn like a host row, but it is not in the vault: no
 * checkbox, no drag, and its menu only opens it or its settings. A click or Enter opens it.
 */
export function LocalRow({ view, tabIndex, rowRef, onNavigate }: Props) {
  const os = useLocalInfo((s) => s.info?.os ?? null);
  const state = useLocalState();
  const [menu, setMenu] = useState(false);
  const closeMenu = () => setMenu(false);
  // R-05: unmounted while its menu is open, it gives the menu registry back.
  useEffect(() => (menu ? () => releaseMenu("local") : undefined), [menu]);
  const trigger = useRef<HTMLButtonElement>(null);
  // A failed fetch at startup is retried when the row comes back on screen.
  useEffect(loadLocalInfo, []);
  const name = os ? osName(os) : "Not detected yet";
  const mark = (
    <OsMark glyph={osGlyph(os)} label={state ? `${name}, ${STATUS_LABEL[state].toLowerCase()}` : name} state={state} />
  );
  const actions = (
    <Menu.Root
      open={menu}
      onOpenChange={(o) => {
        if (o) claimMenu("local", closeMenu);
        else releaseMenu("local");
        setMenu(o);
      }}
    >
      <Menu.Trigger
        ref={trigger}
        className="ibtn"
        aria-label={`Actions for ${LOCAL_TITLE}`}
        title={`Actions for ${LOCAL_TITLE}`}
        onClick={(e) => e.stopPropagation()}
      >
        <Icon name="more" />
      </Menu.Trigger>
      <Menu.Portal>
        <Menu.Positioner className="menu-pos" align="end" sideOffset={4} collisionPadding={0}>
          <Menu.Popup className="menu" finalFocus={() => (menuReplaced("local") ? false : (trigger.current ?? true))}>
            <Menu.Item className="menu-item" onClick={() => openLocal()}>
              Open
            </Menu.Item>
            <Menu.Item className="menu-item" onClick={() => openLocal(true)}>
              Open in new tab
            </Menu.Item>
            <Menu.Separator className="menu-sep" />
            <Menu.Item className="menu-item" onClick={openLocalSettings}>
              Local terminal settings…
            </Menu.Item>
          </Menu.Popup>
        </Menu.Positioner>
      </Menu.Portal>
    </Menu.Root>
  );
  const row = {
    role: "row",
    ref: rowRef,
    tabIndex,
    "aria-label": `${LOCAL_TITLE}, ${LOCAL_ROUTE}`,
    // A grid row in a multi-select grid, but never part of a selection.
    "aria-selected": false,
    onClick: (e: MouseEvent<HTMLElement>) => {
      // React bubbles clicks from the portalled menu through here; only the row's own DOM counts.
      const t = e.target;
      if (t instanceof Element && e.currentTarget.contains(t) && !t.closest("button")) openLocal();
    },
    onKeyDown: (e: KeyboardEvent<HTMLElement>) => {
      if (e.target !== e.currentTarget) return;
      if (e.key === "ArrowDown" || e.key === "ArrowRight" || e.key === "End") {
        e.preventDefault();
        onNavigate(e.key === "End" ? "last" : "first");
      } else if (e.key === "Enter") {
        e.preventDefault();
        openLocal();
      } else if (e.key === "ContextMenu" || (e.shiftKey && e.key === "F10")) {
        e.preventDefault();
        trigger.current?.click();
      }
    },
    onContextMenu: (e: MouseEvent) => {
      if (viaBackdrop(e)) return;
      e.preventDefault();
      claimMenu("local", closeMenu);
      setMenu(true);
    },
  };
  return view === "list" ? (
    <tr {...row}>
      <td>
        <span className="sr">Built in</span>
      </td>
      <td>
        <span className="ht-name">
          {mark}
          {LOCAL_TITLE}
        </span>
      </td>
      <td className="mono">{LOCAL_ROUTE}</td>
      <td className="dim">{name}</td>
      <td>
        <span className="sr">No tags</span>
      </td>
      <td className="ht-act">{actions}</td>
    </tr>
  ) : (
    <div className="tile" {...row}>
      <div role="gridcell" className="tile-top">
        {/* Where a host tile has its checkbox, so the glyphs line up. */}
        <span className="tile-nocheck" aria-hidden="true" />
        {mark}
        <span className="ht-name">{LOCAL_TITLE}</span>
        {actions}
      </div>
      <div role="gridcell" className="mono dim">
        {LOCAL_ROUTE}
      </div>
      <div role="gridcell">
        <span className="sr">No tags</span>
      </div>
    </div>
  );
}
