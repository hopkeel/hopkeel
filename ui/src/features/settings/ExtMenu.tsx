import { Menu } from "@base-ui/react/menu";
import { copyText } from "../../app/clipboard";
import { prefsOf, useExtStore } from "../../extensions/prefs";
import { useLocalInfo } from "../local/local";
import { osName } from "../os/osGlyph";
import { setExtensionOn } from "../../extensions/registry";
import type { ExtensionManifest } from "../../extensions/types";

export const useOn = (id: string) => useExtStore((s) => prefsOf(s, id).on);

/** The extension's letter mark; grey while it is off. */
export const ExtIcon = ({ m, on, big }: { m: ExtensionManifest; on: boolean; big?: boolean }) => (
  <span className="ext-icon" data-big={big || undefined} data-off={!on || undefined} aria-hidden="true">
    {m.name.slice(0, 1)}
  </span>
);

export const REPORT_COPIED = "Copied. Paste it into a new issue on Hopline's project page.";

/** A plain-text problem report: no network, no opener (P37; a real issue URL waits for a published repo). */
export const problemReport = (m: ExtensionManifest) => {
  const os = useLocalInfo.getState().info?.os;
  return [
    "Hopline problem report",
    `Extension: ${m.name} ${m.version} (built in)`,
    `Hopline: ${APP_VERSION}`,
    `OS: ${os ? osName(os) : "not detected"}`,
    "",
    "What happened:",
    "",
  ].join("\n");
};

/** ⋯ for an extension: Turn on/off (list rows only) and Report a problem…; built-ins have no Uninstall. */
export function ExtMenu({
  m,
  flip,
  onReport,
}: {
  m: ExtensionManifest;
  flip?: boolean;
  onReport: (note: string) => void;
}) {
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
            <Menu.Item
              className="rcard-mi"
              onClick={() =>
                void copyText(problemReport(m)).then(
                  () => onReport(REPORT_COPIED),
                  () => onReport("Could not copy the report."),
                )
              }
            >
              Report a problem…
            </Menu.Item>
          </Menu.Popup>
        </Menu.Positioner>
      </Menu.Portal>
    </Menu.Root>
  );
}
