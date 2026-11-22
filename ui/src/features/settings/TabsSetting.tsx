import { useEffect, useRef } from "react";
import { setSetting, useSettings, type TabMode } from "../../state/tabs";
import { useUi } from "../../state/ui";

const MODES: readonly [TabMode, string][] = [
  ["top", "On top"],
  ["left", "On the left"],
];

/** Settings › Appearance › Tabs (board OwnerTabs "Change the tab mode"): two pictures, then the left-bar options,
 * dimmed while the tabs are on top. "Tab settings…" in the strip menu scrolls here. */
export function TabsSetting() {
  const mode = useSettings((s) => s.tabMode);
  const hover = useSettings((s) => s.expandOnHover);
  const group = useSettings((s) => s.groupByVault);
  const wanted = useUi((s) => s.settingsFocus === "tabs");
  const here = useRef<HTMLDivElement>(null);
  useEffect(() => {
    if (!wanted) return;
    here.current?.scrollIntoView?.({ block: "center" });
    here.current?.querySelector<HTMLInputElement>("input:checked")?.focus();
    useUi.setState({ settingsFocus: null });
  }, [wanted]);
  const top = mode === "top";
  return (
    <div ref={here}>
      <div className="set-row set-row-top">
        <div className="set-text">
          <span className="set-label" id="set-tabs">
            Tabs
          </span>
          <span className="set-note">Where your session tabs sit.</span>
        </div>
        <div role="radiogroup" aria-labelledby="set-tabs" className="set-pics">
          {MODES.map(([id, label]) => (
            <label key={id} className="set-pic" data-on={mode === id || undefined}>
              <input
                type="radio"
                name="tab-mode"
                className="set-pic-input"
                checked={mode === id}
                onChange={() => setSetting({ tabMode: id })}
              />
              <span className="set-pic-art" data-mode={id} aria-hidden="true">
                <span />
                <span />
              </span>
              {label}
            </label>
          ))}
        </div>
      </div>
      <Switch
        label="Expand on hover"
        note="When the left bar is collapsed, resting on it shows the full list over the terminal."
        on={hover}
        disabled={top}
        flip={() => setSetting({ expandOnHover: !hover })}
      />
      <Switch
        label="Group by vault"
        note="Left tabs sit under their vault instead of in the order you opened them."
        on={group}
        disabled={top}
        flip={() => setSetting({ groupByVault: !group })}
      />
      <p className="set-note set-pics-foot">These apply to tabs on the left. Drag the bar's edge to set its width.</p>
    </div>
  );
}

function Switch(p: { label: string; note: string; on: boolean; disabled: boolean; flip: () => void }) {
  return (
    <div className="set-row" data-dim={p.disabled || undefined}>
      <div className="set-text">
        <span className="set-label">{p.label}</span>
        <span className="set-note">{p.note}</span>
      </div>
      <button
        className="set-switch"
        role="switch"
        aria-checked={p.on}
        aria-label={p.label}
        disabled={p.disabled}
        title={p.disabled ? "Move the tabs to the left to use this" : undefined}
        onClick={p.flip}
      />
    </div>
  );
}
