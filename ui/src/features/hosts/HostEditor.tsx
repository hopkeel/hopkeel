import { copyText } from "../../app/clipboard";
import { useEffect, useId, useMemo, useRef, useState } from "react";
import { commands, type HostForm, type TotpTarget } from "../../bindings";
import { TotpField } from "../totp/TotpField";
import {
  errText,
  mutate,
  personalVaultId,
  useAdminOnlyProbes,
  useHosts,
  useSameVault,
  useSecretBlock,
} from "../../state/hosts";
import { hasNewSecrets, useFirstSecret, type FirstSecretAnswer } from "../vaults/FirstSecret";
import { reloadFailed, reloadLanded } from "../../state/ui";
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
  inheritedIdentity,
  inheritedIdentityRow,
  inheritedJump,
  loadChain,
  BlockedHint,
  SavedIn,
  nearest,
  normaliseIdentity,
  mergedEnv,
  same,
  SecCard,
  termText,
  type Level,
  useEditorDirty,
} from "./common";
import { ProxyRow, inheritedProxy } from "./ProxyRow";
import { RunOnConnectRow, startupSeen } from "./RunOnConnectRow";
import { HostTunnels } from "../tunnels/HostTunnels";
import { EnvSection } from "./env/EnvSection";
import { RouteSection } from "./RouteSection";
import { useEnvEditor } from "./env/useEnvEditor";

const blank = (folder: string[], vaultId: string | null): HostForm => ({
  id: null,
  // The vault the Hosts nav was in when New host opened; null disables Save ("Choose a vault").
  vault_id: vaultId,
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

/** Host settings: own fields plus inheritable ones with their source. `hostId` null creates a host in `folder`.
 * `section` "tunnels" scrolls to the Tunnels section (the Tunnels tab's New tunnel). */
export function HostEditor({
  hostId,
  folder,
  vaultId = null,
  section,
  onClose,
  onSaved,
}: {
  hostId: string | null;
  folder: string[];
  /** The vault a new host goes in (ignored for a saved host). */
  vaultId?: string | null;
  section?: "tunnels";
  /** Cancel, ×, Esc: the host asks first when there are unsaved changes. */
  onClose: () => void;
  onSaved: () => void;
}) {
  const formId = useId();
  const tunnels = useRef<HTMLDivElement>(null);
  const [f, setF] = useState<HostForm | null>(null);
  const [chain, setChain] = useState<Level[]>([]);
  const env = useEnvEditor();
  const resetEnv = env.reset;
  const [folderText, setFolderText] = useState("");
  const [err, setErr] = useState<string | null>(null);
  // The form as loaded; unsaved changes are any difference from it (chip and reset buttons included).
  const [initial, setInitial] = useState<unknown>(null);
  const identities = useHosts((s) => s.identities);
  const vaults = useHosts((s) => s.vaults);
  const totpTarget = useMemo<TotpTarget | null>(() => (hostId ? { type: "Host", value: hostId } : null), [hostId]);

  // `folder` must be referentially stable (the caller passes state or a constant), or this reloads the form; a new
  // `folder` array is how a clean editor reloads when its host changed under it (`markEditorGone`).
  useEffect(() => {
    let live = true;
    (hostId ? commands.getHost(hostId) : Promise.resolve(blank(folder, vaultId))).then(
      (h) => {
        if (!live || !reloadLanded()) return;
        setF(h);
        setFolderText(h.folder.join("/"));
        resetEnv(h.env);
        setInitial({ f: h, folderText: h.folder.join("/") });
        loadChain(h.folder, h.vault_id).then(setChain, (e) => setErr(errText(e)));
      },
      (e) => {
        if (!live) return;
        reloadFailed();
        setErr(errText(e));
      },
    );
    return () => {
      live = false;
    };
  }, [hostId, folder, vaultId, resetEnv]);
  const loaded = f !== null;
  useEffect(() => {
    if (loaded && section === "tunnels") tunnels.current?.scrollIntoView?.({ block: "start" });
  }, [loaded, section]);
  const dirty = f !== null && (env.dirty || !same({ f, folderText }, initial));
  useEditorDirty(dirty ? f.label.trim() || "the new host" : null);
  const first = useFirstSecret();
  const secretWhy = useSecretBlock(f?.vault_id);
  const moveWhyId = useId();
  // The admin-only rule, judged by core for this form (re-review N2): the folder typed, each other identity and each
  // jump host that could be added. Only asked when the rule holds this person back.
  const sameVault = useSameVault(f?.vault_id);
  const vaultIds = useHosts((s) => s.identities)
    .filter(sameVault)
    .map((i) => i.id);
  const jumpIds = useHosts((s) => s.hosts)
    .filter((h) => sameVault(h) && h.id !== hostId)
    .map((h) => h.id);
  const base = f && {
    type: "SaveHost" as const,
    host_id: hostId,
    folder: splitPath(folderText),
    identity: f.identity,
    no_identity: f.no_identity,
    jump: f.jump,
  };
  const probes = base
    ? [
        base,
        ...vaultIds.map((identity) => ({ ...base, identity, no_identity: false })),
        ...jumpIds.map((j) => ({ ...base, jump: [...(f.jump ?? []), j] })),
      ]
    : [];
  const answers = useAdminOnlyProbes(f?.vault_id, probes);
  const moveWhy = answers[0] ?? null;
  const identityWhy = (id: string) => answers[1 + vaultIds.indexOf(id)] ?? null;
  const jumpWhy = (id: string) => answers[1 + vaultIds.length + jumpIds.indexOf(id)] ?? null;

  if (!f)
    return (
      <Flyover title={hostId ? "Loading…" : "New host"} onClose={onClose}>
        {err ? (
          <p role="alert" className="err">
            {err}
          </p>
        ) : (
          <p>Loading…</p>
        )}
      </Flyover>
    );
  const set = (p: Partial<HostForm>) => setF({ ...f, ...p });

  const inhId = inheritedIdentity(chain);
  const inhIdRow = inheritedIdentityRow(inhId);
  const resolvedId = f.no_identity ? null : (f.identity ?? inhId?.value ?? null);
  const idUser = identities.find((i) => i.id === resolvedId)?.username;
  const inhJump = inheritedJump(chain, f.id);
  const inhTerm = nearest(chain, "terminal");
  const inhProxy = inheritedProxy(chain);

  const block =
    (hostId
      ? null
      : !f.vault_id
        ? "Choose a vault"
        : vaults.find((v) => v.id === f.vault_id)?.read_only
          ? "This vault is read-only for you"
          : null) ?? moveWhy;

  async function save() {
    if (!f || block) return;
    const vars = env.saved();
    if ("error" in vars) return setErr(vars.error);
    const form = {
      ...normaliseIdentity(f, inhId),
      username: f.username?.trim() || null,
      folder: splitPath(folderText),
      env: vars.env,
      jump: f.jump && same(f.jump, inhJump?.value ?? []) ? null : f.jump,
      terminal: f.terminal && same(f.terminal, inhTerm?.value ?? EMPTY_TERM) ? null : f.terminal,
      // The Run on connect body this editor showed: approved only while it is still the stored one.
      startup_seen: await startupSeen(f),
    };
    // A sealed value or proxy password into a team vault: the first-secret confirm first (owner R2 F5).
    const into = form.vault_id;
    let answer: FirstSecretAnswer = "save";
    if (into && hasNewSecrets(form)) {
      try {
        answer = await first.ask({
          vaultId: into,
          name: f.label || "this host",
          folder: form.folder,
          personal: !hostId,
        });
      } catch (x) {
        return setErr(errText(x));
      }
      if (answer === "cancel") return;
    }
    const saving = answer === "personal" ? { ...form, vault_id: personalVaultId() } : form;
    const e = await mutate(() => commands.saveHost(saving));
    if (e) return setErr(e);
    if (into) first.confirmed(into);
    onSaved();
  }

  return (
    <Flyover
      title={hostId ? `Edit ${f.label}` : "New host"}
      onClose={onClose}
      footer={
        <>
          {hostId && f.vault_id && (
            <button
              type="button"
              className="btn he-link"
              title="A hopkeel:// link that opens a connect confirm for this host"
              onClick={() => void copyText(`hopkeel://connect/${f.vault_id}/${hostId}`).catch(() => {})}
            >
              Copy link
            </button>
          )}
          <button type="button" className="btn" onClick={onClose}>
            Cancel
          </button>
          <BlockedHint reason={block} />
          <button type="submit" form={formId} className="btn btn-primary" disabled={!!block} title={block ?? undefined}>
            Save
          </button>
        </>
      }
    >
      <SavedIn id={f.vault_id} />
      {first.dialog}
      <p>Values from the folders above are shown dimmed; change one to set it for this host only.</p>
      <form
        id={formId}
        className="editor"
        onSubmit={(e) => {
          e.preventDefault();
          save();
        }}
      >
        <SecCard title="General">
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
              // A folder core would refuse (the admin-only rule) says why; Save waits.
              aria-describedby={moveWhy ? moveWhyId : undefined}
              placeholder="prod/replicas"
              onChange={(e) => setFolderText(e.target.value)}
              onBlur={() => {
                const next = splitPath(folderText);
                set({ folder: next });
                // The inherited values come from the folder chain, so a new folder reloads it.
                if (next.join("/") !== f.folder.join("/"))
                  loadChain(next, f.vault_id).then(setChain, (e) => setErr(errText(e)));
              }}
            />
          </label>
          <BlockedHint id={moveWhyId} reason={moveWhy} />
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
        </SecCard>
        <SecCard title="Login">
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
              vaultId={f.vault_id}
              held={identityWhy}
              label="Identity for this host"
              inherited={inhIdRow}
              value={identityChoice(f)}
              onChange={(v) => set(fromIdentityChoice(v))}
            />
          </InheritRow>
          <TotpField target={totpTarget} />
          <RunOnConnectRow vaultId={f.vault_id} value={f} chain={chain} onChange={(v) => set(v)} />
        </SecCard>
        <RouteSection
          vaultId={f.vault_id}
          value={f.jump}
          inherited={inhJump}
          exclude={f.id}
          held={jumpWhy}
          dest={{ label: f.label || "new host", address: `${f.hostname || "address"}:${f.port ?? 22}` }}
          onChange={(jump) => set({ jump })}
        >
          <ProxyRow value={f} inherited={inhProxy} onChange={(v) => set(v)} secretWhy={secretWhy} />
        </RouteSection>

        <EnvSection
          ed={env}
          owner={hostId ? { type: "Host", value: hostId } : null}
          inherited={mergedEnv(chain)}
          where="host"
          secretWhy={secretWhy}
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
          <AgentForwardRow value={f.agent_forward} chain={chain} onChange={(agent_forward) => set({ agent_forward })} />
        </SecCard>
      </form>
      {/* Outside the form: tunnels save on their own, and their buttons must not submit the host. */}
      <div ref={tunnels}>
        {hostId ? (
          <HostTunnels hostId={hostId} hostLabel={f.label} />
        ) : (
          <SecCard title="Tunnels">
            <p className="dim">Save the host to add tunnels.</p>
          </SecCard>
        )}
      </div>
      <div className="editor">
        {!f.username?.trim() && !resolvedId && <p className="dim">Connecting will need a username or an identity.</p>}
        {err && (
          <p role="alert" className="err">
            {err}
          </p>
        )}
      </div>
    </Flyover>
  );
}
