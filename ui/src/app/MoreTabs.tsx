import { Menu } from "@base-ui/react/menu";
import { useEffect, useRef } from "react";
import { isMenuKey } from "./ItemMenu";
import { useMenu, viaBackdrop } from "./menus";
import { TabFace, useSessionView, type TabFaceProps } from "./tabView";

/**
 * The strip's "+N": a text button (A-08 rule 4) for the tabs that do not fit, opening a menu of them in strip order
 * with each tab's own face. Choosing one activates it, which brings it into the strip; focus then goes to it.
 * A session row's right-click, Shift+F10 or Menu key opens that tab's own menu (`onMenu`), at the "+N" button.
 */
export function MoreTabs({
  hidden,
  tool,
  onActivate,
  onMenu,
}: {
  hidden: readonly string[];
  /** A tool tab's face (label, icon); null for a session tab. */
  tool: (id: string) => TabFaceProps | null;
  onActivate: (id: string) => void;
  /** Opens session tab `id`'s tab menu (it replaces this one); `byKey` when the keyboard asked. */
  onMenu?: (id: string, byKey: boolean) => void;
}) {
  const chosen = useRef<string | null>(null);
  const menu = useMenu();
  const n = hidden.length;
  // Every tab fits again (the window widened, tabs closed) while the menu is open: close it and free the registry.
  const { open, onOpenChange } = menu.root;
  const empty = n === 0;
  useEffect(() => {
    if (empty && open) onOpenChange(false);
  }, [empty, open, onOpenChange]);
  if (empty) return null;
  const say = `${n} more ${n === 1 ? "tab" : "tabs"}`;
  return (
    // A right-click on the open menu's backdrop reaches here through the portal: hand it to what is under the pointer.
    <span className="tov" onContextMenu={(e) => viaBackdrop(e)}>
      <Menu.Root {...menu.root}>
        <Menu.Trigger className="tov-more" aria-label={say} aria-haspopup="menu" title={say}>
          +{n}
        </Menu.Trigger>
        <Menu.Portal>
          <Menu.Positioner className="tab-menu-pos" side="bottom" align="start" sideOffset={2} collisionPadding={4}>
            <Menu.Popup
              className="tab-menu tov-menu"
              aria-label="More tabs"
              finalFocus={() => {
                const id = chosen.current;
                chosen.current = null;
                if (!menu.finalFocus()) return false;
                return (id && document.getElementById(`tab-${id}`)) || true;
              }}
            >
              {hidden.map((id) => (
                <Menu.Item
                  key={id}
                  className="tab-mi tov-mi"
                  onClick={() => {
                    chosen.current = id;
                    onActivate(id);
                  }}
                  onContextMenu={
                    onMenu && !tool(id)
                      ? (e) => {
                          e.preventDefault();
                          e.stopPropagation();
                          onMenu(id, false);
                        }
                      : undefined
                  }
                  onKeyDown={
                    onMenu && !tool(id)
                      ? (e) => {
                          if (!isMenuKey(e)) return;
                          e.preventDefault();
                          e.stopPropagation();
                          onMenu(id, true);
                        }
                      : undefined
                  }
                >
                  <Row id={id} tool={tool(id)} />
                </Menu.Item>
              ))}
            </Menu.Popup>
          </Menu.Positioner>
        </Menu.Portal>
      </Menu.Root>
    </span>
  );
}

function Row({ id, tool }: { id: string; tool: TabFaceProps | null }) {
  const v = useSessionView(id, false);
  const face = tool ?? v;
  return face && <TabFace {...face} />;
}
