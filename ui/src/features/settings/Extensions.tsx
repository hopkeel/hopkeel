import { useEffect, useState } from "react";
import { listExtensions } from "../../extensions/registry";
import type { ExtensionManifest } from "../../extensions/types";
import { useUi } from "../../state/ui";
import { ExtensionPage } from "./ExtensionPage";
import { ExtIcon, ExtMenu, useOn } from "./ExtMenu";
import { useItemMenu } from "../../app/ItemMenu";

type RowProps = { m: ExtensionManifest; selected: boolean; onPick: () => void; onReport: (note: string) => void };
function Row({ m, selected, onPick, onReport }: RowProps) {
  const on = useOn(m.id);
  // The row's right-click (and Shift+F10 on it) opens its ⋯ menu (A-09).
  const menu = useItemMenu();
  return (
    // oxlint-disable-next-line jsx-a11y/no-static-element-interactions -- the right-click is a pointer shortcut for the row's ⋯ menu; Shift+F10 on the row's button opens it
    <div
      className="ext-row"
      data-selected={selected || undefined}
      onContextMenu={menu.onContextMenu()}
      onKeyDown={(e) => void menu.onKey("", e)}
    >
      <button className="ext-pick" aria-pressed={selected} onClick={onPick}>
        <ExtIcon m={m} on={on} />
        <span className="ext-text">
          <span className="ext-line">
            <span className="ext-name">{m.name}</span>
            <span className="ext-ver">{m.version}</span>
            {!on && <span className="ext-off">Off</span>}
          </span>
          <span className="ext-blurb">{m.blurb}</span>
        </span>
      </button>
      <ExtMenu m={m} flip menu={menu} onReport={onReport} />
    </div>
  );
}

/** Settings › Extensions (Extensions board, minus install, update and uninstall controls: built-ins only, ruling 4). */
export function Extensions() {
  const exts = listExtensions();
  // A card's "Extension settings…" names its extension: open that page (adjusted during render), then clear the request.
  const focusId = useUi((s) => s.extensionFocus);
  const [sel, setSel] = useState(() => focusId ?? exts[0]?.id);
  if (focusId && focusId !== sel) setSel(focusId);
  const [note, setNote] = useState<string | null>(null);
  const cur = exts.find((m) => m.id === sel) ?? exts[0];
  const wanted = useUi((s) => s.settingsFocus === "extensions" || s.extensionFocus !== null);
  useEffect(() => {
    if (wanted) useUi.setState({ settingsFocus: null, extensionFocus: null });
  }, [wanted]);
  return (
    <div className="ext-wrap">
      <section aria-label="Installed extensions" className="ext-list">
        <h2>Extensions</h2>
        {exts.map((m) => (
          <Row key={m.id} m={m} selected={m.id === cur?.id} onPick={() => setSel(m.id)} onReport={setNote} />
        ))}
        {exts.length === 0 ? (
          <p className="ext-note">No extensions yet.</p>
        ) : (
          <p className="ext-note">
            Open an extension to turn it on or off. Turning one off removes its cards and views at once and stops its
            refreshes. Its settings are kept.
          </p>
        )}
        <p className="ext-note" role="status">
          {note}
        </p>
      </section>
      {cur && <ExtensionPage key={cur.id} m={cur} onReport={setNote} />}
    </div>
  );
}
