import { menuReplaced } from "./menus";
import { Menu } from "@base-ui/react/menu";
import { useId, useMemo, useRef } from "react";
import { ONE_PANE, closePane, focusedOf, splitPane, splitRefusal, useFocused, usePanes } from "../features/panes/panes";
import { PICK_KEY, togglePick, useSplit } from "../features/split/split";
import { useSessions } from "../state/sessions";
import { setActive } from "../state/ui";
import { CLOSE_KEY, IS_MAC } from "./platform";
import { MenuIcon, MenuNote, focusLeft } from "./ItemMenu";
import { saveOutput, stopSaving } from "../features/terminal/saveOutput";
import { TabEditItems } from "./TabEditItems";
import { enterFullscreen } from "../features/remote/fullscreen";
import { MENU_ICON } from "./menuIcons";

/** Where tab `id`'s menu opens: at the tab, or at the "+N" button while the tab sits in it (out of the strip). */
function tabAt(id: string): Element | undefined {
  const wrap = document.getElementById(`tab-${id}`)?.parentElement;
  return (wrap?.hasAttribute("data-over") ? document.querySelector(".tov-more") : wrap) ?? undefined;
}

/** The session tab whose menu is (or was last) open, and whether the keyboard opened it. */
export type TabMenuTarget = { id: string; byKey: boolean };

/**
 * The tab context menu, anchored to the tab (a tab in "+N": that button): Pin/Unpin, Connection log, Save output…,
 * Edit host… / Edit identity… / Edit folder settings… (a saved host's), Split right/down, Broadcast…,
 * Close pane, Close tab,
 * Close other tabs, Close tabs to the right. Pane actions act on the tab's focused pane.
 * `order` is the strip's visual order; pinned tabs are never closed from here.
 */
export function TabMenu({
  menu,
  open,
  onOpenChange,
  pinned,
  order,
  onClose,
}: {
  menu: TabMenuTarget | null;
  open: boolean;
  onOpenChange: (open: boolean) => void;
  pinned: readonly string[];
  order: readonly string[];
  onClose: (id: string) => void;
}) {
  const popup = useRef<HTMLDivElement>(null);
  // Set by "Connection log": focus then goes into that tab's log panel instead of back to the tab.
  const toLog = useRef<string | null>(null);
  // Set by "Close pane": focus then goes into the pane that takes over, as the pane header's × does.
  const toPane = useRef<string | null>(null);
  // Set by "Full screen": focus then goes to that remote desktop's display, which captures the keyboard.
  const toDisplay = useRef<string | null>(null);
  const id = menu?.id;
  // A new anchor for each tab: Base UI reads a function anchor only as the menu mounts, so a menu reopened on another
  // tab before it unmounted (a right-click there with this one open) stayed at the first tab.
  // Read live, and with the element as its context, so the menu follows its tab as the strip lays out again (review M1).
  const anchor = useMemo(
    () =>
      id === undefined
        ? null
        : {
            getBoundingClientRect: () => tabAt(id)?.getBoundingClientRect() ?? new DOMRect(),
            get contextElement() {
              return tabAt(id);
            },
          },
    [id],
  );
  // Its tab closed under it (a shortcut, another menu's Close other tabs): the menu goes with it.
  const gone = id !== undefined && !order.includes(id);
  const isPinned = id !== undefined && pinned.includes(id);
  const closeAll = (xs: readonly string[]) => xs.filter((x) => !pinned.includes(x)).forEach(onClose);
  const split = usePanes((s) => id !== undefined && s.trees[id]?.kind === "split");
  const uid = useId();
  /** A greyed item says why, as text under its label (P88): its name, description and note. */
  const why = (key: string, label: string, reason: string | false) =>
    reason
      ? {
          props: { disabled: true, "aria-label": label, "aria-describedby": `${uid}-${key}` },
          note: <MenuNote id={`${uid}-${key}`}>{reason}</MenuNote>,
        }
      : { props: { disabled: false }, note: null };
  const broadcast = why("bc", "Broadcast…", !split && ONE_PANE);
  const closePaneWhy = why("cp", "Close pane", !split && ONE_PANE);
  const closeTab = why("ct", "Close tab", isPinned && "Unpin the tab to close it.");
  const full = (id !== undefined && splitRefusal(id)) || false;
  const splitRight = why("sr", "Split right", full);
  const splitDown = why("sd", "Split down", full);
  const picked = useSplit((s) => id !== undefined && s.picked.includes(id));
  // Save output acts on the tab's focused pane, like the pane actions.
  const focused = useFocused(id ?? "");
  const savePane = id === undefined ? undefined : (focused ?? id);
  const paneUp = useSessions((s) => savePane !== undefined && s.sessions[savePane]?.state === "up");
  const saving = useSessions((s) => savePane !== undefined && !!s.sessions[savePane]?.saving);
  const save = why("so", "Save output…", !paneUp && !saving && "Connect first.");
  // A remote desktop tab: one pane and no shell, so only Pin (it is restored like any tab) and the strip's own items.
  const remote = useSessions((s) => id !== undefined && !!s.sessions[id]?.target.remote);
  const remoteUp = useSessions((s) => id !== undefined && s.sessions[id]?.state === "up");
  const fullWhy = why("fs", "Full screen", !remoteUp && "Connect first.");
  return (
    <Menu.Root
      open={open && !gone}
      onOpenChange={onOpenChange}
      // Opened from the keyboard (no trigger to press): start on the first item, as a trigger's menu does.
      onOpenChangeComplete={(o) => {
        if (o && menu?.byKey)
          popup.current?.querySelector<HTMLElement>('[role="menuitem"]:not([aria-disabled="true"])')?.focus();
      }}
    >
      <Menu.Portal>
        <Menu.Positioner
          className="tab-menu-pos"
          anchor={anchor}
          side="bottom"
          align="start"
          sideOffset={2}
          collisionPadding={4}
        >
          <Menu.Popup
            ref={popup}
            className="tab-menu"
            aria-label="Tab actions"
            finalFocus={() => {
              if (menuReplaced("tabs")) return false;
              // An item put focus outside the menu (an edit item's editor took it): it stays there. An edit that opened
              // nothing leaves it in the menu, so it comes back to the tab below (review M1).
              if (focusLeft(popup.current)) return false;
              const log = toLog.current;
              toLog.current = null;
              const fsId = toDisplay.current;
              toDisplay.current = null;
              const display =
                fsId && document.querySelector<HTMLElement>(`[data-pane="${CSS.escape(fsId)}"] .rd-display`);
              if (display) return display;
              const heir = toPane.current;
              toPane.current = null;
              const input =
                heir && document.querySelector<HTMLElement>(`[data-pane="${CSS.escape(heir)}"] .xterm-helper-textarea`);
              if (input) return input;
              const panel = log && document.querySelector<HTMLElement>(`#connlog-${CSS.escape(log)} [role="log"]`);
              if (panel) return panel;
              return id ? (document.getElementById(`tab-${id}`) ?? true) : true;
            }}
          >
            {id !== undefined && (
              <>
                <Menu.Item className="tab-mi" onClick={() => useSessions.getState().setPinned(id, !isPinned)}>
                  <MenuIcon name={MENU_ICON.pin} />
                  {isPinned ? "Unpin tab" : "Pin tab"}
                </Menu.Item>
                {remote && (
                  <Menu.Item
                    className="tab-mi"
                    aria-keyshortcuts="F11"
                    {...fullWhy.props}
                    onClick={() => {
                      setActive(id);
                      toDisplay.current = id;
                      enterFullscreen(id);
                    }}
                  >
                    <MenuIcon name={MENU_ICON.fullScreen} />
                    Full screen
                    <kbd aria-hidden="true">F11</kbd>
                    {fullWhy.note}
                  </Menu.Item>
                )}
                {!remote && (
                  <>
                    <Menu.Item
                      className="tab-mi"
                      onClick={() => {
                        const pane = focusedOf(id) ?? id;
                        toLog.current = pane;
                        useSessions.getState().setLogOpen(pane, true);
                        setActive(id);
                      }}
                    >
                      <MenuIcon name={MENU_ICON.log} />
                      Connection log
                    </Menu.Item>
                    {saving ? (
                      <Menu.Item className="tab-mi" onClick={() => savePane && void stopSaving(savePane)}>
                        <MenuIcon name={MENU_ICON.stop} />
                        Stop saving output
                      </Menu.Item>
                    ) : (
                      <Menu.Item
                        className="tab-mi"
                        {...save.props}
                        onClick={() => savePane && void saveOutput(savePane)}
                      >
                        <MenuIcon name={MENU_ICON.download} />
                        Save output…
                        {save.note}
                      </Menu.Item>
                    )}
                    {/* Remote desktop tabs offer no edit items: nothing of theirs is edited in Hopkeel. */}
                    <TabEditItems sessionId={savePane} tabId={id} />
                    <Menu.Separator className="tab-menu-sep" />
                    <Menu.Item
                      className="tab-mi"
                      {...splitRight.props}
                      onClick={() => {
                        splitPane(id, "row");
                        setActive(id);
                      }}
                    >
                      <MenuIcon name={MENU_ICON.splitRight} />
                      Split right
                      {splitRight.note}
                    </Menu.Item>
                    <Menu.Item
                      className="tab-mi"
                      {...splitDown.props}
                      onClick={() => {
                        splitPane(id, "column");
                        setActive(id);
                      }}
                    >
                      <MenuIcon name={MENU_ICON.splitDown} />
                      Split down
                      {splitDown.note}
                    </Menu.Item>
                  </>
                )}
                <Menu.Item className="tab-mi" aria-keyshortcuts="Control+Space" onClick={() => togglePick(id)}>
                  <MenuIcon name={MENU_ICON.pick} />
                  {picked ? "Unpick from split view" : "Pick for split view"}
                  <kbd aria-hidden="true">{PICK_KEY}</kbd>
                </Menu.Item>
                {!remote && (
                  <>
                    <Menu.Item
                      className="tab-mi"
                      {...broadcast.props}
                      onClick={() => usePanes.setState({ picking: id })}
                    >
                      <MenuIcon name={MENU_ICON.broadcast} />
                      Broadcast…
                      {broadcast.note}
                    </Menu.Item>
                    <Menu.Item
                      className="tab-mi"
                      {...closePaneWhy.props}
                      onClick={() => {
                        const pane = focusedOf(id);
                        if (!pane) return;
                        closePane(id, pane);
                        toPane.current = focusedOf(id);
                      }}
                    >
                      <MenuIcon name={MENU_ICON.close} />
                      Close pane
                      {closePaneWhy.note}
                    </Menu.Item>
                  </>
                )}
                <Menu.Separator className="tab-menu-sep" />
                <Menu.Item
                  className="tab-mi"
                  {...closeTab.props}
                  aria-keyshortcuts={IS_MAC ? "Meta+W" : "Control+W"}
                  onClick={() => onClose(id)}
                >
                  <MenuIcon name={MENU_ICON.close} />
                  Close tab<kbd aria-hidden="true">{CLOSE_KEY}</kbd>
                  {closeTab.note}
                </Menu.Item>
                <Menu.Item className="tab-mi" onClick={() => closeAll(order.filter((x) => x !== id))}>
                  <MenuIcon name={MENU_ICON.close} />
                  Close other tabs
                </Menu.Item>
                <Menu.Item className="tab-mi" onClick={() => closeAll(order.slice(order.indexOf(id) + 1))}>
                  <MenuIcon name={MENU_ICON.close} />
                  Close tabs to the right
                </Menu.Item>
              </>
            )}
          </Menu.Popup>
        </Menu.Positioner>
      </Menu.Portal>
    </Menu.Root>
  );
}
