import { setOption } from "../../extensions/prefs";
import { useHosts } from "../../state/hosts";
import { setExtensionOn, setViewVisible, useExtensionPrefs } from "../../extensions/registry";
import type { ExtensionManifest, OptionSpec, OptionValue } from "../../extensions/types";
import { isHidden, setHidden, useRailPrefs } from "../rail/prefs";
import { ExtIcon, ExtMenu } from "./ExtMenu";
import { WhereItRuns } from "./WhereItRuns";

function OptionField({ id, s, v }: { id: string; s: OptionSpec; v: OptionValue | undefined }) {
  if (s.kind === "boolean")
    return (
      <label className="ext-field">
        <span>{s.label}</span>
        <input type="checkbox" checked={v === true} onChange={(e) => setOption(id, s.key, e.target.checked)} />
      </label>
    );
  if (s.kind === "select")
    return (
      <label className="ext-field">
        <span>{s.label}</span>
        <select className="ext-inp ext-select" value={String(v)} onChange={(e) => setOption(id, s.key, e.target.value)}>
          {s.choices.map((c) => (
            <option key={c.value} value={c.value}>
              {c.label}
            </option>
          ))}
        </select>
      </label>
    );
  return (
    <label className="ext-field">
      <span>{s.label}</span>
      <span className="ext-pct">
        {/* Uncontrolled so a half-typed number is not snapped back; only values in range are saved. */}
        <input
          className="ext-inp"
          type="number"
          aria-label={s.label}
          min={s.min}
          max={s.max}
          defaultValue={typeof v === "number" ? v : s.default}
          onChange={(e) => {
            const n = e.target.valueAsNumber;
            if (n >= s.min && n <= s.max) setOption(id, s.key, n);
          }}
        />
        %
      </span>
    </label>
  );
}

/** One extension's settings: header with its switch, then Permissions, Where it runs, Options and Adds. */
export function ExtensionPage({ m, onReport }: { m: ExtensionManifest; onReport: (note: string) => void }) {
  const p = useExtensionPrefs(m.id);
  const railHidden = useRailPrefs((r) => r.hidden);
  const hosts = useHosts((s) => s.hosts);
  const adds = [
    ...(m.railCards ?? []).map((c) => {
      const id = `${m.id}.${c.id}`;
      return {
        id,
        title: c.title,
        where: "rail card",
        visible: !isHidden(railHidden, { id, defaultHidden: c.defaultHidden }),
        set: (v: boolean) => setHidden([id], !v),
      };
    }),
    ...(m.sideViews ?? []).map((v) => {
      const id = `${m.id}.${v.id}`;
      const set = (on: boolean) => setViewVisible(m.id, id, on);
      return { id, title: v.title, where: "side-pane view", visible: !p.hidden.includes(id), set };
    }),
  ];
  return (
    <section aria-label={`${m.name} settings`} className="ext-page">
      <div className="ext-head">
        <ExtIcon m={m} on={p.on} big />
        <div className="ext-title">
          <span className="ext-big">{m.name}</span>
          <span className="ext-sub">{m.version} · Built into Hopline</span>
        </div>
        <span className="ext-state">{p.on ? "On" : "Off"}</span>
        <button
          className="set-switch"
          role="switch"
          aria-checked={p.on}
          aria-label={`Enable ${m.name}`}
          onClick={() => setExtensionOn(m.id, !p.on)}
        />
        <ExtMenu m={m} onReport={onReport} />
      </div>
      <div>
        <h3>Permissions</h3>
        {m.permissions.map((t) => (
          <div key={t} className="ext-perm">
            <span aria-hidden="true">●</span>
            <span>{t}</span>
          </div>
        ))}
      </div>
      <WhereItRuns
        id={m.id}
        where={p.where}
        answers={Object.keys(p.answers).filter((h) => hosts.some((x) => x.id === h)).length}
      />
      <div>
        <h3>Options</h3>
        {!p.on ? (
          <p className="ext-dim">Turn the extension on to change its options.</p>
        ) : m.options.length === 0 ? (
          <p className="ext-dim">This extension has no options.</p>
        ) : (
          m.options.map((s) => <OptionField key={s.key} id={m.id} s={s} v={p.options[s.key]} />)
        )}
      </div>
      <div>
        <h3>Adds</h3>
        {adds.map((a) => (
          <label key={a.id} className="ext-field ext-add">
            <span>
              <b>{a.title}</b> <span className="ext-dim">· {a.where}</span>
            </span>
            <span className="ext-vis">
              <input
                type="checkbox"
                aria-label={`${a.title} · ${a.where} visible`}
                checked={a.visible && p.on}
                disabled={!p.on}
                onChange={(e) => a.set(e.target.checked)}
              />
              Visible
            </span>
          </label>
        ))}
      </div>
    </section>
  );
}
