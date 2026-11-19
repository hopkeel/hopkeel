import { useEffect, useId, useMemo, useRef, useState } from "react";
import { commands, type HostForm, type TotpTarget } from "../../bindings";
import { TotpField } from "../totp/TotpField";
import { errText, mutate, useHosts } from "../../state/hosts";
import {
  AgentForwardRow,
  DetectOsRow,
  EMPTY_TERM,
  EnvRow,
  IdentitySelect,
  InheritRow,
  JumpPicker,
  Modal,
  TerminalEditor,
  fromIdentityChoice,
  identityChoice,
  inheritedIdentity,
  inheritedIdentityRow,
  jumpText,
  inheritedJump,
  loadChain,
  nearest,
  normaliseIdentity,
  parseEnv,
  same,
  termText,
  type Level,
} from "./common";
import { ProxyRow, inheritedProxy } from "./ProxyRow";
import { HostTunnels } from "../tunnels/HostTunnels";

const blank = (folder: string[]): HostForm => ({
  id: null,
  label: "",
  hostname: "",
  port: null,
  username: null,
  folder,
  identity: null,
  no_identity: false,
  jump: null,
  env: {},
  startup_snippet: null,
  tags: [],
  terminal: null,
  detect_os: null,
  agent_forward: null,
  proxy: null,
  no_proxy: false,
});
export const splitPath = (t: string) =>
  t
    .split("/")
    .map((x) => x.trim())
    .filter(Boolean);
const envLines = (e: Record<string, string>) =>
  Object.entries(e)
    .map(([k, v]) => `${k}=${v}`)
    .join("\n");

/** Host settings: own fields plus inheritable ones with their source. `hostId` null creates a host in `folder`.
 * `section` "tunnels" scrolls to the Tunnels section (the Tunnels tab's New tunnel). */
export function HostEditor({
  hostId,
  folder,
  section,
  onClose,
}: {
  hostId: string | null;
  folder: string[];
  section?: "tunnels";
  onClose: () => void;
}) {
  const formId = useId();
  const tunnels = useRef<HTMLDivElement>(null);
  const [f, setF] = useState<HostForm | null>(null);
  const [chain, setChain] = useState<Level[]>([]);
  const [env, setEnv] = useState("");
  const [folderText, setFolderText] = useState("");
  const [err, setErr] = useState<string | null>(null);
  const identities = useHosts((s) => s.identities);
  const totpTarget = useMemo<TotpTarget | null>(() => (hostId ? { type: "Host", value: hostId } : null), [hostId]);

  // `folder` must be referentially stable (the caller passes state or a constant), or this reloads the form.
  useEffect(() => {
    (hostId ? commands.getHost(hostId) : Promise.resolve(blank(folder))).then(
      (h) => {
        setF(h);
        setFolderText(h.folder.join("/"));
        setEnv(envLines(h.env));
        loadChain(h.folder).then(setChain, (e) => setErr(errText(e)));
      },
      (e) => setErr(errText(e)),
    );
  }, [hostId, folder]);
  const loaded = f !== null;
  useEffect(() => {
    if (loaded && section === "tunnels") tunnels.current?.scrollIntoView?.({ block: "start" });
  }, [loaded, section]);

  if (!f)
    return (
      <Modal title="Host settings" onClose={onClose}>
        {err ? (
          <p role="alert" className="err">
            {err}
          </p>
        ) : (
          <p>Loading…</p>
        )}
      </Modal>
    );
  const set = (p: Partial<HostForm>) => setF({ ...f, ...p });

  const inhId = inheritedIdentity(chain);
  const inhIdRow = inheritedIdentityRow(inhId);
  const resolvedId = f.no_identity ? null : (f.identity ?? inhId?.value ?? null);
  const idUser = identities.find((i) => i.id === resolvedId)?.username;
  const inhJump = inheritedJump(chain, f.id);
  const inhTerm = nearest(chain, "terminal");
  const inhProxy = inheritedProxy(chain);

  async function save() {
    if (!f) return;
    const form = {
      ...normaliseIdentity(f, inhId),
      username: f.username?.trim() || null,
      folder: splitPath(folderText),
      env: parseEnv(env),
      jump: f.jump && same(f.jump, inhJump?.value ?? []) ? null : f.jump,
      terminal: f.terminal && same(f.terminal, inhTerm?.value ?? EMPTY_TERM) ? null : f.terminal,
    };
    const e = await mutate(() => commands.saveHost(form));
    if (e) setErr(e);
    else onClose();
  }

  return (
    <Modal title={hostId ? `Edit ${f.label}` : "New host"} onClose={onClose} wide>
      <p>Values from the folders above are shown dimmed; change one to set it for this host only.</p>
      <form
        id={formId}
        className="editor"
        onSubmit={(e) => {
          e.preventDefault();
          save();
        }}
      >
        <h3>General</h3>
        <label>
          Name
          <input required value={f.label} onChange={(e) => set({ label: e.target.value })} />
        </label>
        <label>
          Address
          <input required value={f.hostname} onChange={(e) => set({ hostname: e.target.value })} />
        </label>
        <label>
          Port
          <input
            type="number"
            min={1}
            max={65535}
            placeholder="22"
            value={f.port ?? ""}
            onChange={(e) => set({ port: e.target.value ? Number(e.target.value) : null })}
          />
        </label>
        <label>
          Folder
          <input
            value={folderText}
            placeholder="prod/replicas"
            onChange={(e) => setFolderText(e.target.value)}
            onBlur={() => {
              const next = splitPath(folderText);
              set({ folder: next });
              // The inherited values come from the folder chain, so a new folder reloads it.
              if (next.join("/") !== f.folder.join("/")) loadChain(next).then(setChain, (e) => setErr(errText(e)));
            }}
          />
        </label>
        <label>
          Tags
          <input
            value={f.tags.join(" ")}
            placeholder="postgres eu-west"
            onChange={(e) =>
              set({
                tags: e.target.value
                  .split(/[\s,]+/)
                  .map((t) => t.replace(/^#/, ""))
                  .filter(Boolean),
              })
            }
          />
        </label>

        <h3>Login</h3>
        <label>
          Username
          <input
            autoComplete="off"
            value={f.username ?? ""}
            placeholder={idUser ?? "e.g. admin"}
            onChange={(e) => set({ username: e.target.value })}
          />
        </label>
        <InheritRow label="Identity" own={f.identity !== null || f.no_identity} inherited={inhIdRow}>
          <IdentitySelect
            label="Identity for this host"
            inherited={inhIdRow}
            value={identityChoice(f)}
            onChange={(v) => set(fromIdentityChoice(v))}
          />
        </InheritRow>
        <TotpField target={totpTarget} />

        <h3>Route</h3>
        <InheritRow
          label="Jump through"
          own={f.jump !== null}
          inherited={inhJump && { value: jumpText(inhJump.value), from: inhJump.from }}
          reset={() => set({ jump: null })}
        >
          <JumpPicker value={f.jump ?? inhJump?.value ?? []} exclude={f.id} onChange={(jump) => set({ jump })} />
        </InheritRow>
        <ProxyRow value={f} inherited={inhProxy} onChange={(v) => set(v)} />

        <h3>Environment &amp; terminal</h3>
        <EnvRow
          env={env}
          setEnv={setEnv}
          chain={chain}
          textareaLabel="Variables for this host, one KEY=value per line; merged over the folders' variables"
        />
        <InheritRow
          label="Terminal"
          own={f.terminal !== null}
          inherited={inhTerm && { value: termText(inhTerm.value), from: inhTerm.from }}
          reset={() => set({ terminal: null })}
        >
          <TerminalEditor
            value={f.terminal}
            inherited={inhTerm?.value ?? null}
            onChange={(terminal) => set({ terminal })}
          />
        </InheritRow>
        <DetectOsRow value={f.detect_os} chain={chain} onChange={(detect_os) => set({ detect_os })} />
        <AgentForwardRow value={f.agent_forward} chain={chain} onChange={(agent_forward) => set({ agent_forward })} />
      </form>
      {/* Outside the form: tunnels save on their own, and their buttons must not submit the host. */}
      <div ref={tunnels}>
        {hostId ? (
          <HostTunnels hostId={hostId} hostLabel={f.label} />
        ) : (
          <p className="dim">Save the host to add tunnels.</p>
        )}
      </div>
      <div className="editor">
        {!f.username?.trim() && !resolvedId && <p className="dim">Connecting will need a username or an identity.</p>}
        {err && (
          <p role="alert" className="err">
            {err}
          </p>
        )}
        <div className="dlg-actions">
          <button type="button" className="btn" onClick={onClose}>
            Cancel
          </button>
          <button type="submit" form={formId} className="btn btn-primary">
            Save
          </button>
        </div>
      </div>
    </Modal>
  );
}
