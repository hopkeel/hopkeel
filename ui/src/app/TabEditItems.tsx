import { Menu } from "@base-ui/react/menu";
import { useSessions } from "../state/sessions";
import { sessionEditItems, useEditScope } from "./editTargets";
import { MenuIcon } from "./ItemMenu";

/**
 * The tab menu's edit group for pane `sessionId`: Edit host…, Edit identity…, Edit folder settings… (owner,
 * 2026-12-05), then a separator; nothing for a local shell, a quick connect or a host this device can't edit.
 */
export function TabEditItems({ sessionId, tabId }: { sessionId: string | undefined; tabId: string | undefined }) {
  const hostId = useSessions((s) => (sessionId ? (s.sessions[sessionId]?.hostId ?? null) : null));
  // The items read the host list as it is now; these re-render them when it changes under the open menu.
  useEditScope();
  // The editor gives focus back to this tab, the one whose menu it was (even a background tab, review M3).
  const items = sessionEditItems(hostId, () => (tabId ? document.getElementById(`tab-${tabId}`) : null));
  if (items.length === 0) return null;
  return (
    <>
      <Menu.Separator className="tab-menu-sep" />
      {items.map((it) => (
        <Menu.Item key={it.id} className="tab-mi" onClick={it.onClick}>
          <MenuIcon name={it.icon} />
          {it.label}
        </Menu.Item>
      ))}
    </>
  );
}
