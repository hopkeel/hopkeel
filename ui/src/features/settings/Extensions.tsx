import { useEffect, useState } from "react";
import { listExtensions } from "../../extensions/registry";
import type { ExtensionManifest } from "../../extensions/types";
import { useUi } from "../../state/ui";
import { ExtensionPage } from "./ExtensionPage";
import { ExtIcon, ExtMenu, useOn } from "./ExtMenu";

function Row({ m, selected, onPick }: { m: ExtensionManifest; selected: boolean; onPick: () => void }) {
  const on = useOn(m.id);
  return (
    <div className="ext-row" data-selected={selected || undefined}>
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
      <ExtMenu m={m} flip />
    </div>
  );
}

/** Settings › Extensions (Extensions board, minus install, update and uninstall controls: built-ins only, ruling 4). */
export function Extensions() {
  const exts = listExtensions();
  const [sel, setSel] = useState(exts[0]?.id);
  const cur = exts.find((m) => m.id === sel) ?? exts[0];
  // Opened from the rail (Extensions…, Extension settings…): the section is showing now, so clear the request.
  const wanted = useUi((s) => s.settingsFocus === "extensions");
  useEffect(() => {
    if (wanted) useUi.setState({ settingsFocus: null });
  }, [wanted]);
  return (
    <div className="ext-wrap">
      <section aria-label="Installed extensions" className="ext-list">
        <h2>Extensions</h2>
        {exts.map((m) => (
          <Row key={m.id} m={m} selected={m.id === cur?.id} onPick={() => setSel(m.id)} />
        ))}
        {exts.length === 0 ? (
          <p className="ext-note">No extensions yet.</p>
        ) : (
          <p className="ext-note">
            Open an extension to turn it on or off. Turning one off removes its cards and views at once and stops it
            running anything. Its settings are kept.
          </p>
        )}
      </section>
      {cur && <ExtensionPage key={cur.id} m={cur} />}
    </div>
  );
}
