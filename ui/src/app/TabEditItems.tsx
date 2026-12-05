import { Menu } from "@base-ui/react/menu";
import { useHosts } from "../state/hosts";
import { useSessions } from "../state/sessions";
import { sessionEditItems } from "./editTargets";

/**
 * The tab menu's edit group for pane `sessionId`: Edit host…, Edit identity…, Edit folder settings… (owner,
 * 2026-12-05), then a separator; nothing for a local shell, a quick connect or a host this device can't edit.
 * `onPick` runs first, so the menu leaves focus with the editor that opens.
 */
export function TabEditItems({ sessionId, onPick }: { sessionId: string | undefined; onPick: () => void }) {
  const hostId = useSessions((s) => (sessionId ? (s.sessions[sessionId]?.hostId ?? null) : null));
  // The items read the host list as it is now; these re-render them when it changes under the open menu.
  useHosts((s) => s.hosts);
  useHosts((s) => s.identities);
  useHosts((s) => s.vaults);
  const items = sessionEditItems(hostId);
  if (items.length === 0) return null;
  return (
    <>
      <Menu.Separator className="tab-menu-sep" />
      {items.map((it) => (
        <Menu.Item
          key={it.id}
          className="tab-mi"
          onClick={() => {
            onPick();
            it.onClick();
          }}
        >
          {it.label}
        </Menu.Item>
      ))}
    </>
  );
}
