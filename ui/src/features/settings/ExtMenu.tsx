import { Menu } from "@base-ui/react/menu";
import { commands } from "../../bindings";
import { prefsOf, useExtStore } from "../../extensions/prefs";
import { setExtensionOn } from "../../extensions/registry";
import type { ExtensionManifest } from "../../extensions/types";

export const useOn = (id: string) => useExtStore((s) => prefsOf(s, id).on);

/** The extension's letter mark; grey while it is off. */
export const ExtIcon = ({ m, on, big }: { m: ExtensionManifest; on: boolean; big?: boolean }) => (
  <span className="ext-icon" data-big={big || undefined} data-off={!on || undefined} aria-hidden="true">
    {m.name.slice(0, 1)}
  </span>
);

/** ⋯ for an extension: Turn on/off (list rows only) and Report a problem…; built-ins have no Uninstall. */
export function ExtMenu({ m, flip }: { m: ExtensionManifest; flip?: boolean }) {
  const on = useOn(m.id);
  return (
    <Menu.Root>
      <Menu.Trigger className="ext-more" aria-label={`More for ${m.name}`} title="More">
        <svg width="14" height="14" viewBox="0 0 14 14" aria-hidden="true">
          <circle cx="3" cy="7" r="1.3" fill="currentColor" />
          <circle cx="7" cy="7" r="1.3" fill="currentColor" />
          <circle cx="11" cy="7" r="1.3" fill="currentColor" />
        </svg>
      </Menu.Trigger>
      <Menu.Portal>
        <Menu.Positioner className="rcard-menu-pos" align="end" sideOffset={4} collisionPadding={0}>
          <Menu.Popup className="rcard-menu ext-menu">
            {flip && (
              <Menu.Item className="rcard-mi" onClick={() => setExtensionOn(m.id, !on)}>
                {on ? "Turn off" : "Turn on"}
              </Menu.Item>
            )}
            {/* Opens the project's issue page in the browser; the URL is fixed in the app, not sent from here. */}
            <Menu.Item className="rcard-mi" onClick={() => void commands.reportProblem().catch(() => {})}>
              Report a problem…
            </Menu.Item>
          </Menu.Popup>
        </Menu.Positioner>
      </Menu.Portal>
    </Menu.Root>
  );
}
