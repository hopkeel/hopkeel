import { copyText } from "../../app/clipboard";
import { prefsOf, useExtStore } from "../../extensions/prefs";
import { useLocalInfo } from "../local/local";
import { osName } from "../os/osGlyph";
import { setExtensionOn } from "../../extensions/registry";
import type { ExtensionManifest } from "../../extensions/types";
import { ItemMenu, useItemMenu, type ItemMenuState } from "../../app/ItemMenu";
import { MENU_ICON } from "../../app/menuIcons";

export const useOn = (id: string) => useExtStore((s) => prefsOf(s, id).on);

/** The extension's letter mark; grey while it is off. */
export const ExtIcon = ({ m, on, big }: { m: ExtensionManifest; on: boolean; big?: boolean }) => (
  <span className="ext-icon" data-big={big || undefined} data-off={!on || undefined} aria-hidden="true">
    {m.name.slice(0, 1)}
  </span>
);

export const REPORT_COPIED = "Copied. Paste it into a new issue on Hopkeel's project page.";

/** A plain-text problem report: no network, no opener (P37; a real issue URL waits for a published repo). */
export const problemReport = (m: ExtensionManifest) => {
  const os = useLocalInfo.getState().info?.os;
  return [
    "Hopkeel problem report",
    `Extension: ${m.name} ${m.version} (built in)`,
    `Hopkeel: ${APP_VERSION}`,
    `OS: ${os ? osName(os) : "not detected"}`,
    "",
    "What happened:",
    "",
  ].join("\n");
};

/** ⋯ for an extension: Turn on/off (list rows only) and Report a problem…; built-ins have no Uninstall. `m` (the menu)
 * is the row's own when its right-click opens the same menu. */
export function ExtMenu({
  m,
  flip,
  menu: shared,
  onReport,
}: {
  m: ExtensionManifest;
  flip?: boolean;
  menu?: ItemMenuState;
  onReport: (note: string) => void;
}) {
  const on = useOn(m.id);
  const own = useItemMenu();
  const items = [
    ...(flip
      ? [
          {
            id: "flip",
            label: on ? "Turn off" : "Turn on",
            icon: MENU_ICON.none,
            onClick: () => setExtensionOn(m.id, !on),
          },
        ]
      : []),
    {
      id: "report",
      label: "Report a problem…",
      icon: MENU_ICON.none,
      onClick: () =>
        void copyText(problemReport(m)).then(
          () => onReport(REPORT_COPIED),
          () => onReport("Could not copy the report."),
        ),
    },
  ];
  return (
    <ItemMenu
      m={shared ?? own}
      items={items}
      label={`More for ${m.name}`}
      variant="card"
      triggerClass="ext-more"
      popupClass="ext-menu"
    />
  );
}
