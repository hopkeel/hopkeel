import { useEffect, useState } from "react";
import { commands, type HostForm } from "../../bindings";
import { errText, mutate, useHosts } from "../../state/hosts";
import {
  EMPTY_TERM, IdentitySelect, InheritRow, JumpPicker, Modal, TerminalEditor, envText, identityName, jumpText, inheritedJump, loadChain, mergedEnv, nearest, parseEnv, termText, type Level,
} from "./common";

const blank = (folder: string[]): HostForm => ({ id: null, label: "", hostname: "", port: null, username: null, folder, identity: null, jump: null, env: {}, startup_snippet: null, tags: [], terminal: null });
export const splitPath = (t: string) => t.split("/").map((x) => x.trim()).filter(Boolean);
const envLines = (e: Record<string, string>) => Object.entries(e).map(([k, v]) => `${k}=${v}`).join("\n");

/** Host settings: own fields plus inheritable ones with their source. `hostId` null creates a host in `folder`. */
export function HostEditor({ hostId, folder, onClose }: { hostId: string | null; folder: string[]; onClose: () => void }) {
  const [f, setF] = useState<HostForm | null>(null);
  const [chain, setChain] = useState<Level[]>([]);
  const [env, setEnv] = useState<string | null>(null); // null: no host-level variables
  const [folderText, setFolderText] = useState("");
  const [err, setErr] = useState<string | null>(null);
  const identities = useHosts((s) => s.identities);

  useEffect(() => {
    (hostId ? commands.getHost(hostId) : Promise.resolve(blank(folder))).then((h) => {
      setF(h); setFolderText(h.folder.join("/"));
      setEnv(Object.keys(h.env).length ? envLines(h.env) : null);
    }, (e) => setErr(errText(e)));
  }, [hostId]); // eslint-disable-line react-hooks/exhaustive-deps
  const folderKey = f?.folder.join("/");
  useEffect(() => { if (f) loadChain(f.folder).then(setChain, (e) => setErr(errText(e))); }, [folderKey]); // eslint-disable-line react-hooks/exhaustive-deps

  if (!f) return <Modal title="Host settings" onClose={onClose}>{err ? <p role="alert" className="err">{err}</p> : <p>Loading…</p>}</Modal>;
  const set = (p: Partial<HostForm>) => setF({ ...f, ...p });

  const inhId = nearest(chain, "identity");
  const resolvedId = f.identity !== null ? f.identity || null : inhId?.value ?? null;
  const idUser = identities.find((i) => i.id === resolvedId)?.username;
  const inhJump = inheritedJump(chain, f.id);
  const inhTerm = nearest(chain, "terminal");
  const inhEnv = mergedEnv(chain);
  const envFrom = [...new Set(Object.values(inhEnv).map((x) => x.from))].join(" + ");

  async function save() {
    if (!f) return;
    const form = { ...f, username: f.username?.trim() || null, folder: splitPath(folderText), identity: f.identity || null, env: env === null ? {} : parseEnv(env) };
    const e = await mutate(() => commands.saveHost(form));
    e ? setErr(e) : onClose();
  }

  return (
    <Modal title={hostId ? `Edit ${f.label}` : "New host"} onClose={onClose} wide>
      <p>Anything you don't set here comes from the folders above. Override a value to change it for this host only.</p>
      <form className="editor" onSubmit={(e) => { e.preventDefault(); save(); }}>
        <h3>General</h3>
        <label>Name<input required value={f.label} onChange={(e) => set({ label: e.target.value })} /></label>
        <label>Address<input required value={f.hostname} onChange={(e) => set({ hostname: e.target.value })} /></label>
        <label>Port<input type="number" min={1} max={65535} placeholder="22" value={f.port ?? ""} onChange={(e) => set({ port: e.target.value ? Number(e.target.value) : null })} /></label>
        <label>Folder<input value={folderText} placeholder="prod/replicas" onChange={(e) => setFolderText(e.target.value)}
          onBlur={() => set({ folder: splitPath(folderText) })} /></label>
        <label>Tags<input value={f.tags.join(" ")} placeholder="postgres eu-west" onChange={(e) => set({ tags: e.target.value.split(/[\s,]+/).map((t) => t.replace(/^#/, "")).filter(Boolean) })} /></label>

        <h3>Login</h3>
        <label>Username<input autoComplete="off" value={f.username ?? ""} placeholder={idUser ?? "e.g. admin"} onChange={(e) => set({ username: e.target.value })} /></label>
        <InheritRow label="Identity" own={f.identity !== null} shown="None — sign in with username only"
          inherited={inhId && { value: identityName(inhId.value), from: inhId.from }}
          editor={<IdentitySelect label="Identity for this host" value={f.identity} onChange={(identity) => set({ identity: identity ?? "" })} />}
          onOverride={() => set({ identity: inhId?.value ?? "" })} onReset={() => set({ identity: null })} />

        <h3>Route</h3>
        <InheritRow label="Jump through" own={f.jump !== null} shown="Direct"
          inherited={inhJump && { value: jumpText(inhJump.value), from: inhJump.from }}
          editor={<JumpPicker value={f.jump ?? []} exclude={f.id} onChange={(jump) => set({ jump })} />}
          onOverride={() => set({ jump: inhJump?.value ?? [] })} onReset={() => set({ jump: null })} />

        <h3>Environment &amp; terminal</h3>
        <InheritRow label="Variables" own={env !== null} shown="None"
          inherited={Object.keys(inhEnv).length ? { value: envText(Object.fromEntries(Object.entries(inhEnv).map(([k, v]) => [k, v.value]))), from: envFrom } : null}
          editor={<textarea aria-label="Variables for this host, one KEY=value per line; merged over the folders' variables" rows={3} value={env ?? ""} onChange={(e) => setEnv(e.target.value)} />}
          onOverride={() => setEnv("")} onReset={() => setEnv(null)} />
        <InheritRow label="Terminal" own={f.terminal !== null} shown="Defaults"
          inherited={inhTerm && { value: termText(inhTerm.value), from: inhTerm.from }}
          editor={<TerminalEditor value={f.terminal ?? EMPTY_TERM} onChange={(terminal) => set({ terminal })} />}
          onOverride={() => set({ terminal: inhTerm?.value ?? EMPTY_TERM })} onReset={() => set({ terminal: null })} />

        {!f.username?.trim() && !resolvedId && <p className="dim">Connecting will need a username or an identity.</p>}
        {err && <p role="alert" className="err">{err}</p>}
        <div className="dlg-actions">
          <button type="button" className="btn" onClick={onClose}>Cancel</button>
          <button type="submit" className="btn btn-primary">Save</button>
        </div>
      </form>
    </Modal>
  );
}
