import { Menu } from "@base-ui/react/menu";
import { useRef } from "react";
import { useSessions } from "../state/sessions";
import { setActive } from "../state/ui";
import { CLOSE_KEY } from "./platform";

/** The session tab whose menu is (or was last) open, and whether the keyboard opened it. */
export type TabMenuTarget = { id: string; byKey: boolean };

/**
 * The tab context menu, anchored to the tab: Pin/Unpin, Connection log, Close tab, Close other tabs, Close tabs to the right.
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
  const id = menu?.id;
  const isPinned = id !== undefined && pinned.includes(id);
  const closeAll = (xs: readonly string[]) => xs.filter((x) => !pinned.includes(x)).forEach(onClose);
  return (
    <Menu.Root
      open={open}
      onOpenChange={onOpenChange}
      // Opened from the keyboard (no trigger to press): start on the first item, as a trigger's menu does.
      onOpenChangeComplete={(o) => {
        if (o && menu?.byKey) popup.current?.querySelector<HTMLElement>('[role="menuitem"]')?.focus();
      }}
    >
      <Menu.Portal>
        <Menu.Positioner
          className="tab-menu-pos"
          anchor={() => (id ? (document.getElementById(`tab-${id}`)?.parentElement ?? null) : null)}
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
              const log = toLog.current;
              toLog.current = null;
              const panel = log && document.querySelector<HTMLElement>(`#connlog-${CSS.escape(log)} [role="log"]`);
              if (panel) return panel;
              return id ? (document.getElementById(`tab-${id}`) ?? true) : true;
            }}
          >
            {id !== undefined && (
              <>
                <Menu.Item className="tab-mi" onClick={() => useSessions.getState().setPinned(id, !isPinned)}>
                  {isPinned ? "Unpin tab" : "Pin tab"}
                </Menu.Item>
                <Menu.Item
                  className="tab-mi"
                  onClick={() => {
                    toLog.current = id;
                    useSessions.getState().setLogOpen(id, true);
                    setActive(id);
                  }}
                >
                  Connection log
                </Menu.Item>
                <Menu.Separator className="tab-menu-sep" />
                <Menu.Item className="tab-mi" disabled={isPinned} onClick={() => onClose(id)}>
                  Close tab<kbd>{CLOSE_KEY}</kbd>
                </Menu.Item>
                <Menu.Item className="tab-mi" onClick={() => closeAll(order.filter((x) => x !== id))}>
                  Close other tabs
                </Menu.Item>
                <Menu.Item className="tab-mi" onClick={() => closeAll(order.slice(order.indexOf(id) + 1))}>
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
