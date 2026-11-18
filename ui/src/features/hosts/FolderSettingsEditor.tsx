import { useEffect, useState } from "react";
import { commands, type FolderSettingsForm } from "../../bindings";
import { errText, mutate, useHosts } from "../../state/hosts";
import {
  EMPTY_TERM, IdentitySelect, InheritRow, JumpPicker, Modal, TerminalEditor, envText, identityName, jumpText, levelName, loadChain, mergedEnv, nearest, parseEnv, termText, type Level,
} from "./common";

const under = (f: string[], path: string[]) => path.length >= f.length && f.every((s, i) => path[i] === s);

/** Settings every host in `folder` inherits; shows the chain above and how many hosts override login. */
export function FolderSettingsEditor({ folder, onClose }: { folder: string[]; onClose: () => void }) {
  const hosts = useHosts((s) => s.hosts);
  const [chain, setChain] = useState<Level[]>([]);
  const [f, setF] = useState<FolderSettingsForm | null>(null);
  const [env, setEnv] = useState<string | null>(null);
  const [overriding, setOverriding] = useState<string[] | null>(null);
  const [err, setErr] = useState<string | null>(null);
  const inside = hosts.filter((h) => under(folder, h.folder));
  const subfolders = new Set(inside.filter((h) => h.folder.length > folder.length).map((h) => h.folder[folder.length])).size;

  useEffect(() => {
    loadChain(folder).then((c) => {
      setChain(c.slice(0, -1));
      const own = c[c.length - 1].s;
      setF(own);
      setEnv(own.env ? Object.entries(own.env).map(([k, v]) => `${k}=${v}`).join("\n") : null);
    }, (e) => setErr(errText(e)));
    // shortcut: one getHost per host because HostSummary has no identity; fine for M1 vault sizes, add a summary field if it gets slow.
    Promise.all(inside.map((h) => commands.getHost(h.id))).then((all) => setOverriding(all.filter((h) => h.identity).map((h) => h.label)), () => setOverriding(null));
  }, [folder.join("/")]); // eslint-disable-line react-hooks/exhaustive-deps

  const name = levelName(folder);
  if (!f) return <Modal title={`Folder settings: ${name}`} onClose={onClose}>{err ? <p role="alert" className="err">{err}</p> : <p>Loading…</p>}</Modal>;
  const set = (p: Partial<FolderSettingsForm>) => setF({ ...f, ...p });
  const inhId = nearest(chain, "identity");
  const inhJump = nearest(chain, "jump");
  const inhTerm = nearest(chain, "terminal");
  const inhEnv = mergedEnv(chain);
  const parent = chain.length ? levelName(chain[chain.length - 1].path) : null;

  async function save() {
    if (!f) return;
    const e = await mutate(() => commands.saveFolderSettings(folder, { ...f, identity: f.identity || null, env: env === null ? null : parseEnv(env) }));
    e ? setErr(e) : onClose();
  }

  return (
    <Modal title={`Folder settings: ${name}`} onClose={onClose} wide>
      <p>Every host in {name} gets these settings.{parent && <> Leave a value inherited to follow <b>{parent}</b>, or override it here.</>} Hosts can still override any of them.</p>
      <div className="editor-split">
        <form className="editor" onSubmit={(e) => { e.preventDefault(); save(); }}>
          <h3>Login</h3>
          <InheritRow label="Identity" own={f.identity !== null} shown="None"
            inherited={inhId && { value: identityName(inhId.value), from: inhId.from }}
            editor={<IdentitySelect label={`Identity for ${name}`} value={f.identity} onChange={(identity) => set({ identity: identity ?? "" })} />}
            onOverride={() => set({ identity: inhId?.value ?? "" })} onReset={() => set({ identity: null })} />
          <h3>Route</h3>
          <InheritRow label="Jump through" own={f.jump !== null} shown="Direct"
            inherited={inhJump && { value: jumpText(inhJump.value), from: inhJump.from }}
            editor={<JumpPicker value={f.jump ?? []} onChange={(jump) => set({ jump })} />}
            onOverride={() => set({ jump: inhJump?.value ?? [] })} onReset={() => set({ jump: null })} />
          <h3>Environment &amp; terminal</h3>
          <InheritRow label="Variables" own={env !== null} shown="None"
            inherited={Object.keys(inhEnv).length ? { value: envText(Object.fromEntries(Object.entries(inhEnv).map(([k, v]) => [k, v.value]))), from: [...new Set(Object.values(inhEnv).map((x) => x.from))].join(" + ") } : null}
            editor={<textarea aria-label={`Variables for ${name}, one KEY=value per line; merged with the parent folders' variables`} rows={3} value={env ?? ""} onChange={(e) => setEnv(e.target.value)} />}
            onOverride={() => setEnv("")} onReset={() => setEnv(null)} />
          <InheritRow label="Terminal" own={f.terminal !== null} shown="Defaults"
            inherited={inhTerm && { value: termText(inhTerm.value), from: inhTerm.from }}
            editor={<TerminalEditor value={f.terminal ?? EMPTY_TERM} onChange={(terminal) => set({ terminal })} />}
            onOverride={() => set({ terminal: inhTerm?.value ?? EMPTY_TERM })} onReset={() => set({ terminal: null })} />
          {err && <p role="alert" className="err">{err}</p>}
          <div className="dlg-actions">
            <button type="button" className="btn" onClick={onClose}>Cancel</button>
            <button type="submit" className="btn btn-primary">Save</button>
          </div>
        </form>
        <aside className="chain" aria-label="Inheritance">
          <h3>How login reaches each host</h3>
          <ol>
            {chain.map((l) => <li key={l.path.join("/") || "/"}><span>{levelName(l.path)}</span><span className="mono dim">{l.s.identity ? identityName(l.s.identity) : "—"}</span></li>)}
            <li data-here="true"><span>{name}</span><span className="mono">{f.identity ? identityName(f.identity) : "—"}</span></li>
          </ol>
          <h3>Affects</h3>
          <p>{inside.length} {inside.length === 1 ? "host" : "hosts"} · {subfolders} {subfolders === 1 ? "subfolder" : "subfolders"}</p>
          {overriding && overriding.length > 0 && (
            <p className="warn-text">{overriding.length} {overriding.length === 1 ? "host" : "hosts"} ({overriding.join(", ")}) {overriding.length === 1 ? "sets its" : "set their"} own login, so changing login here won't affect {overriding.length === 1 ? "it" : "them"}.</p>
          )}
          {overriding && overriding.length === 0 && inside.length > 0 && <p>No host overrides login.</p>}
        </aside>
      </div>
    </Modal>
  );
}
