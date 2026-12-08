import { useEffect, useId, useMemo, useState } from "react";
import { commands, type FolderSettingsForm, type TotpTarget } from "../../bindings";
import { TotpField } from "../totp/TotpField";
import { attempt, errText, inVault, teamIds, useHosts } from "../../state/hosts";
import { outcome } from "../../app/toast";
import { BUSY, SaveButton, useSave } from "../../app/useSave";
import { hasNewSecrets, useFirstSecret } from "../vaults/FirstSecret";
import {
  AgentForwardRow,
  DetectOsRow,
  EMPTY_TERM,
  IdentitySelect,
  InheritRow,
  Flyover,
  TerminalEditor,
  fromIdentityChoice,
  identityChoice,
  identityName,
  inheritedIdentity,
  inheritedIdentityRow,
  levelName,
  loadChain,
  nearest,
  normaliseIdentity,
  mergedEnv,
  same,
  SavedIn,
  SecCard,
  termText,
  type Level,
  useEditorDirty,
} from "./common";
import { RunOnConnectRow, startupSeen } from "./RunOnConnectRow";
import { ProxyRow, inheritedProxy } from "./ProxyRow";
import { HostTunnels } from "../tunnels/HostTunnels";
import { EnvSection } from "./env/EnvSection";
import { RouteSection } from "./RouteSection";
import { useEnvEditor } from "./env/useEnvEditor";

const under = (f: string[], path: string[]) => path.length >= f.length && f.every((s, i) => path[i] === s);

/** Settings every host in `folder` inherits; shows the chain above and how many hosts override login. */
export function FolderSettingsEditor({
  folder,
  vaultId: vaultProp,
  onClose,
  onSaved,
}: {
  folder: string[];
  /** The vault the folder is in; absent: the personal vault. */
  vaultId?: string | null;
  /** Cancel, ×, Esc: the host asks first when there are unsaved changes. */
  onClose: () => void;
  onSaved: () => void;
}) {
  const formId = useId();
  const hosts = useHosts((s) => s.hosts);
  const [chain, setChain] = useState<Level[]>([]);
  const [f, setF] = useState<FolderSettingsForm | null>(null);
  const env = useEnvEditor();
  const resetEnv = env.reset;
  const [overriding, setOverriding] = useState<string[] | null>(null);
  const [err, setErr] = useState<string | null>(null);
  const { saving, run } = useSave();
  const [initial, setInitial] = useState<unknown>(null);
  const personal = useHosts((s) => s.vault?.id ?? "");
  const vaultId = vaultProp ?? personal;
  const vaults = useHosts((s) => s.vaults);
  const totpTarget = useMemo<TotpTarget>(
    () => ({ type: "Folder", value: { vault_id: vaultId, path: folder } }),
    [vaultId, folder],
  );
  const teams = teamIds(vaults);
  const inside = hosts.filter((h) => inVault(h, vaultProp, teams) && under(folder, h.folder));
  const subfolders = new Set(inside.filter((h) => h.folder.length > folder.length).map((h) => h.folder[folder.length]))
    .size;

  // Loads once per folder (the caller passes a stable array); a hosts refresh must not reset the form.
  useEffect(() => {
    loadChain(folder, vaultProp).then(
      (c) => {
        // loadChain always ends with the folder's own level.
        const last = c[c.length - 1];
        if (!last) return;
        setChain(c.slice(0, -1));
        const own = last.s;
        setF(own);
        resetEnv(own.env);
        setInitial({ f: own });
      },
      (e) => setErr(errText(e)),
    );
    // shortcut: one getHost per host because HostSummary has no identity; fine for M1 vault sizes, add a summary field if it gets slow.
    const { hosts: list, vaults: vs } = useHosts.getState();
    const t = teamIds(vs);
    const insideNow = list.filter((h) => inVault(h, vaultProp, t) && under(folder, h.folder));
    Promise.all(insideNow.map((h) => commands.getHost(h.id))).then(
      (all) => setOverriding(all.filter((h) => h.identity || h.no_identity).map((h) => h.label)),
      () => setOverriding(null),
    );
  }, [folder, vaultProp, resetEnv]);

  const name = levelName(folder);
  useEditorDirty(f !== null && (env.dirty || !same({ f }, initial)) ? name : null);
  const first = useFirstSecret();
  if (!f)
    return (
      <Flyover title={`Folder: ${name}`} onClose={onClose}>
        {err ? (
          <p role="alert" className="err">
            {err}
          </p>
        ) : (
          <p>Loading…</p>
        )}
      </Flyover>
    );
  const set = (p: Partial<FolderSettingsForm>) => setF({ ...f, ...p });
  const inhId = inheritedIdentity(chain);
  const inhJump = nearest(chain, "jump");
  const inhTerm = nearest(chain, "terminal");
  const inhProxy = inheritedProxy(chain);
  const inhIdRow = inheritedIdentityRow(inhId);
  const above = chain[chain.length - 1];
  const parent = above ? levelName(above.path) : null;

  async function save() {
    if (!f) return;
    const vars = env.saved();
    if ("error" in vars) return setErr(vars.error);
    const form = {
      ...normaliseIdentity(f, inhId),
      env: Object.keys(vars.env).length ? vars.env : null,
      jump: f.jump && same(f.jump, inhJump?.value ?? []) ? null : f.jump,
      terminal: f.terminal && same(f.terminal, inhTerm?.value ?? EMPTY_TERM) ? null : f.terminal,
      // The Run on connect body this editor showed: approved only while it is still the stored one.
      startup_seen: await startupSeen(f),
    };
    // A sealed value or proxy password into a team vault: the first-secret confirm first (owner R2 F5).
    if (hasNewSecrets(form)) {
      try {
        const answer = await first.ask({ vaultId, name: `folder ${name}`, folder, personal: false });
        if (answer === "cancel") return;
      } catch (x) {
        return setErr(errText(x));
      }
    }
    const r = await run(() => attempt(() => commands.saveFolderSettings(vaultId, folder, form), false));
    if (r === BUSY) return;
    const e = outcome(r, `Saved ${name}`, `Couldn't save ${name}`);
    if (e) return setErr(e);
    first.confirmed(vaultId);
    onSaved();
  }

  return (
    <Flyover
      title={`Folder: ${name}`}
      onClose={onClose}
      footer={
        <>
          <button type="button" className="btn" onClick={onClose}>
            Cancel
          </button>
          <SaveButton saving={saving} form={formId} />
        </>
      }
    >
      <SavedIn id={vaultId} />
      {first.dialog}
      <p>
        Every host in {name} gets these settings.
        {parent && (
          <>
            {" "}
            Leave a value inherited to follow <b>{parent}</b>, or override it here.
          </>
        )}{" "}
        Hosts can still override any of them.
      </p>
      <div className="editor-split">
        <form
          id={formId}
          className="editor"
          onSubmit={(e) => {
            e.preventDefault();
            void save();
          }}
        >
          <SecCard title="Login">
            <InheritRow label="Identity" own={f.identity !== null || f.no_identity} inherited={inhIdRow}>
              <IdentitySelect
                vaultId={vaultProp}
                label={`Identity for ${name}`}
                inherited={inhIdRow}
                value={identityChoice(f)}
                onChange={(v) => set(fromIdentityChoice(v))}
              />
            </InheritRow>
            <TotpField target={totpTarget} />
            <RunOnConnectRow vaultId={vaultId} value={f} chain={chain} onChange={(v) => set(v)} />
          </SecCard>
          <RouteSection
            vaultId={vaultProp}
            value={f.jump}
            inherited={inhJump}
            dest={{ label: `each host in ${name}`, address: "its own address" }}
            onChange={(jump) => set({ jump })}
          >
            <ProxyRow value={f} inherited={inhProxy} onChange={(v) => set(v)} />
          </RouteSection>
          <EnvSection
            ed={env}
            owner={{ type: "Folder", value: { vault_id: vaultId, path: folder } }}
            inherited={mergedEnv(chain)}
            where="folder"
          />
          <SecCard title="Terminal">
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
            <AgentForwardRow
              value={f.agent_forward}
              chain={chain}
              onChange={(agent_forward) => set({ agent_forward })}
            />
          </SecCard>
          {err && (
            <p role="alert" className="err">
              {err}
            </p>
          )}
        </form>
        <aside className="chain" aria-label="Inheritance">
          <h3>How login reaches each host</h3>
          <ol>
            {chain.map((l) => (
              <li key={l.path.join("/") || "/"}>
                <span>{levelName(l.path)}</span>
                <span className="mono dim">
                  {l.s.identity ? identityName(l.s.identity) : l.s.no_identity ? "None" : "—"}
                </span>
              </li>
            ))}
            <li data-here="true">
              <span>{name}</span>
              <span className="mono">{f.identity ? identityName(f.identity) : f.no_identity ? "None" : "—"}</span>
            </li>
          </ol>
          <h3>Affects</h3>
          <p>
            {inside.length} {inside.length === 1 ? "host" : "hosts"} · {subfolders}{" "}
            {subfolders === 1 ? "subfolder" : "subfolders"}
          </p>
          {overriding && overriding.length > 0 && (
            <p className="warn-text">
              {overriding.length} {overriding.length === 1 ? "host" : "hosts"} ({overriding.join(", ")}){" "}
              {overriding.length === 1 ? "sets its" : "set their"} own login, so changing login here won't affect{" "}
              {overriding.length === 1 ? "it" : "them"}.
            </p>
          )}
          {overriding && overriding.length === 0 && inside.length > 0 && <p>No host overrides login.</p>}
        </aside>
      </div>
      {/* Saved on their own, like a host's; every host below inherits them. */}
      <HostTunnels folder={folder} />
    </Flyover>
  );
}
