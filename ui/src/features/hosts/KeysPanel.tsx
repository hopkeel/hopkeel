import { Menu } from "@base-ui/react/menu";
import { useEffect, useState } from "react";
import { copyText } from "../../app/clipboard";
import { commands, type ImportReportDto, type KeySummary, type KeyType } from "../../bindings";
import { errText, mutate, useHosts } from "../../state/hosts";
import { Confirm, Modal, isKeyType, pickFile } from "./common";
import { ReportView } from "./ImportDialog";
import { InstallKeyDialog } from "./InstallKeyDialog";
import { RotateKeyDialog } from "./RotateKeyDialog";
import { Icon, IconButton } from "../../app/icons";
import { InlineRename } from "../../app/InlineRename";
import { useMenu } from "../../app/menus";

const DAY = 86_400_000;
function age(created: string, now = Date.now()) {
  const days = Math.floor((now - Date.parse(created)) / DAY);
  if (!(days >= 0)) return { text: created, old: false };
  const mo = Math.floor(days / 30.44),
    yr = Math.floor(mo / 12);
  const text =
    days < 1 ? "today" : days < 31 ? `${days} d` : yr ? `${yr} yr${mo % 12 ? ` ${mo % 12} mo` : ""}` : `${mo} mo`;
  return { text, old: days > 730 };
}

/** Keychain › Keys: table, detail pane, generate and import. Private keys never reach the UI. */
export function KeysPanel() {
  const keys = useHosts((s) => s.keys);
  const identities = useHosts((s) => s.identities);
  const [selId, setSelId] = useState<string | null>(null);
  const [dialog, setDialog] = useState<"generate" | "import" | null>(null);
  const [report, setReport] = useState<ImportReportDto | null>(null);
  const [err, setErr] = useState<string | null>(null);
  const sel = keys.find((k) => k.id === selId) ?? null;
  const usedBy = (k: KeySummary) =>
    k.used_by.map((id) => identities.find((i) => i.id === id)?.label ?? "unknown identity");

  async function importDir() {
    setErr(null);
    try {
      setReport(await commands.importSshDir());
    } catch (e) {
      setErr(errText(e));
    }
    await useHosts.getState().refresh();
  }

  return (
    <div className="keys">
      <div className="toolbar">
        <button className="btn btn-sm" onClick={importDir}>
          Import from ~/.ssh
        </button>
        <button className="btn btn-sm" onClick={() => setDialog("import")}>
          Import file
        </button>
        <button className="btn btn-sm btn-primary" onClick={() => setDialog("generate")}>
          Generate key
        </button>
      </div>
      {err && (
        <p role="alert" className="err">
          {err}
        </p>
      )}
      <div className="keys-split">
        <div>
          {/* oxlint-disable-next-line jsx-a11y/no-noninteractive-element-to-interactive-role -- APG data grid: a table with role="grid" and selectable rows */}
          <table role="grid" aria-label="Keys" className="ht-list">
            <thead>
              <tr>
                <th>Key</th>
                <th>Fingerprint</th>
                <th>Protection</th>
                <th>Used by</th>
                <th>Age</th>
              </tr>
            </thead>
            <tbody>
              {keys.map((k) => {
                const a = age(k.created);
                return (
                  <tr
                    key={k.id}
                    aria-label={k.label}
                    aria-selected={k.id === selId}
                    tabIndex={0}
                    onClick={() => setSelId(k.id)}
                    onKeyDown={(e) => {
                      if (e.key === "Enter" || e.key === " ") {
                        e.preventDefault();
                        setSelId(k.id);
                      }
                    }}
                  >
                    <td>
                      <b>{k.label}</b> <span className="dim">{k.key_type}</span>
                    </td>
                    <td className="mono">{k.fingerprint}</td>
                    <td className={k.has_passphrase ? "accent-text" : ""}>
                      {k.has_passphrase ? "Passphrase + vault" : "Vault-encrypted"}
                    </td>
                    <td>{usedBy(k).join(", ") || <span className="dim">Not used</span>}</td>
                    <td className={a.old ? "warn-text" : "dim"} title={a.old ? "Older than 2 years" : undefined}>
                      {a.text}
                    </td>
                  </tr>
                );
              })}
            </tbody>
          </table>
          {keys.length === 0 && <p className="empty">No keys yet. Generate one or import from ~/.ssh.</p>}
          <p className="dim small">
            Private keys are encrypted in the vault and never shown in the app. Only the public key can be copied or
            exported.
          </p>
        </div>
        {sel && <KeyDetail key={sel.id} k={sel} usedBy={usedBy(sel)} onDeleted={() => setSelId(null)} />}
      </div>
      {dialog && <NewKeyDialog mode={dialog} onClose={() => setDialog(null)} onCreated={setSelId} />}
      {report && (
        <Modal title="Imported from ~/.ssh" onClose={() => setReport(null)}>
          <ReportView r={report} />
          <div className="dlg-actions">
            <button className="btn" onClick={() => setReport(null)}>
              Close
            </button>
          </div>
        </Modal>
      )}
    </div>
  );
}

function KeyDetail({ k, usedBy, onDeleted }: { k: KeySummary; usedBy: string[]; onDeleted: () => void }) {
  const [pub, setPub] = useState("");
  const [note, setNote] = useState("");
  const [err, setErr] = useState<string | null>(null);
  const [pass, setPass] = useState(false);
  const [confirm, setConfirm] = useState(false);
  const [hostsDialog, setHostsDialog] = useState<"install" | "rotate" | null>(null);
  const a = age(k.created);
  useEffect(() => {
    commands.publicKey(k.id).then(setPub, (e) => setErr(errText(e)));
  }, [k.id]);

  const copy = () =>
    copyText(pub).then(
      () => setNote("Copied."),
      () => setNote("Copy failed."),
    );
  const savePub = () => {
    const url = URL.createObjectURL(new Blob([pub + "\n"], { type: "text/plain" }));
    const el = document.createElement("a");
    el.href = url;
    el.download = `${k.label}.pub`;
    el.click();
    setTimeout(() => URL.revokeObjectURL(url), 10_000); // revoking at once can cancel the download
  };
  return (
    <section className="detail" aria-label={`Key ${k.label}`}>
      <div className="key-head">
        <h3>
          <InlineRename name={k.label} kind="key" onSave={(next) => mutate(() => commands.renameKey(k.id, next))} />
        </h3>
        <KeyMenu
          k={k}
          usedBy={usedBy}
          onRotate={() => setHostsDialog("rotate")}
          onPassphrase={() => setPass(true)}
          onDelete={() => setConfirm(true)}
        />
      </div>
      <p className="dim">
        {k.key_type} · created {k.created}
      </p>
      {a.old && <p className="warn-text">Older than 2 years. Consider replacing it with a new key.</p>}
      <h4>Public key</h4>
      <pre className="pub mono" aria-label="Public key">
        {pub}
      </pre>
      <div className="row">
        <IconButton icon="copy" label="Copy public key" onClick={copy} disabled={!pub} />
        <button className="btn btn-sm" onClick={savePub} disabled={!pub}>
          Save .pub file
        </button>
        <span role="status" className="dim">
          {note}
        </span>
      </div>
      <h4>Used by</h4>
      <p>{usedBy.length ? usedBy.map((u) => `Identity ${u}`).join(", ") : <span className="dim">Nothing yet</span>}</p>
      <div className="row">
        <button className="btn btn-sm" onClick={() => setHostsDialog("install")}>
          Install on hosts…
        </button>
      </div>
      {err && (
        <p role="alert" className="err">
          {err}
        </p>
      )}
      {pass && <PassphraseDialog k={k} onClose={() => setPass(false)} />}
      {hostsDialog === "install" && <InstallKeyDialog k={k} onClose={() => setHostsDialog(null)} />}
      {hostsDialog === "rotate" && <RotateKeyDialog k={k} onClose={() => setHostsDialog(null)} />}
      {confirm && (
        <Confirm
          title={`Delete ${k.label}?`}
          body="The private key is removed from the vault. Servers that only trust this key will refuse you."
          action="Delete key"
          onClose={() => setConfirm(false)}
          onConfirm={async () => {
            const e = await mutate(() => commands.deleteKey(k.id));
            if (!e) onDeleted();
            return e;
          }}
        />
      )}
    </section>
  );
}

/** The detail header's ⋯ (A-08 More actions): Rotate…, Change passphrase…, Delete; a disabled item says why under it. */
function KeyMenu({
  k,
  usedBy,
  onRotate,
  onPassphrase,
  onDelete,
}: {
  k: KeySummary;
  usedBy: readonly string[];
  onRotate: () => void;
  onPassphrase: () => void;
  onDelete: () => void;
}) {
  const inUse =
    usedBy.length === 1
      ? `Can't delete while identity ${usedBy[0]} uses it.`
      : `Can't delete while identities ${usedBy.join(", ")} use it.`;
  const menu = useMenu();
  return (
    <Menu.Root {...menu.root}>
      <Menu.Trigger
        className="ibtn"
        aria-label={`More actions for key ${k.label}`}
        title={`More actions for key ${k.label}`}
      >
        <Icon name="more" />
      </Menu.Trigger>
      <Menu.Portal>
        <Menu.Positioner className="menu-pos" align="end" sideOffset={4}>
          <Menu.Popup finalFocus={menu.finalFocus} className="menu">
            {/* A disabled item's reason is visible text inside it (P88): named by aria-label, described by the note. */}
            <Menu.Item
              className="menu-item"
              disabled={k.hosts === 0}
              aria-label="Rotate…"
              aria-describedby={k.hosts === 0 ? `nohosts-${k.id}` : undefined}
              onClick={onRotate}
            >
              Rotate…
              {k.hosts === 0 && (
                <span id={`nohosts-${k.id}`} className="menu-note dim small">
                  No host signs in with this key, so there is nothing to rotate.
                </span>
              )}
            </Menu.Item>
            <Menu.Item className="menu-item" onClick={onPassphrase}>
              Change passphrase…
            </Menu.Item>
            <Menu.Separator className="menu-sep" />
            <Menu.Item
              className="menu-item danger"
              disabled={usedBy.length > 0}
              aria-label="Delete"
              aria-describedby={usedBy.length ? `inuse-${k.id}` : undefined}
              onClick={onDelete}
            >
              Delete
              {usedBy.length > 0 && (
                <span id={`inuse-${k.id}`} className="menu-note dim small">
                  {inUse}
                </span>
              )}
            </Menu.Item>
          </Menu.Popup>
        </Menu.Positioner>
      </Menu.Portal>
    </Menu.Root>
  );
}

function PassphraseDialog({ k, onClose }: { k: KeySummary; onClose: () => void }) {
  const [pass, setPass] = useState({ old: "", next: "" });
  const [err, setErr] = useState<string | null>(null);
  return (
    <Modal title={`Change passphrase of ${k.label}`} onClose={onClose}>
      <form
        className="col"
        onSubmit={async (e) => {
          e.preventDefault();
          const r = await mutate(() => commands.changeKeyPassphrase(k.id, pass.old || null, pass.next || null));
          setPass({ old: "", next: "" });
          if (r) setErr(r);
          else onClose();
        }}
      >
        {k.has_passphrase && (
          <label>
            Current passphrase
            <input
              type="password"
              autoComplete="current-password"
              value={pass.old}
              onChange={(e) => setPass({ ...pass, old: e.target.value })}
            />
          </label>
        )}
        <label>
          New passphrase (blank removes it)
          <input
            type="password"
            autoComplete="new-password"
            value={pass.next}
            onChange={(e) => setPass({ ...pass, next: e.target.value })}
          />
        </label>
        {err && (
          <p role="alert" className="err">
            {err}
          </p>
        )}
        <div className="dlg-actions key-acts">
          <button type="button" className="btn" onClick={onClose}>
            Cancel
          </button>
          <button type="submit" className="btn btn-primary">
            Change passphrase
          </button>
        </div>
      </form>
    </Modal>
  );
}

function NewKeyDialog({
  mode,
  onClose,
  onCreated,
}: {
  mode: "generate" | "import";
  onClose: () => void;
  onCreated: (id: string) => void;
}) {
  const vault = useHosts((s) => s.vault);
  const [label, setLabel] = useState("");
  const [type, setType] = useState<KeyType>("ed25519");
  const [path, setPath] = useState<string | null>(null);
  const [passphrase, setPassphrase] = useState("");
  const [err, setErr] = useState<string | null>(null);

  async function submit() {
    if (!vault) return setErr("Vault not loaded yet.");
    let id = "";
    const e = await mutate(async () => {
      const k =
        mode === "generate"
          ? await commands.generateKey(label, type, passphrase || null, vault.id)
          : await commands.importKey(label, null, path, passphrase || null, vault.id);
      id = k.id;
    });
    setPassphrase("");
    if (e) return setErr(e);
    onCreated(id);
    onClose();
  }
  const choose = async () => {
    const p = await pickFile("Import private key").catch(() => null);
    if (p) {
      setPath(p);
      if (!label) setLabel(p.split(/[\\/]/).pop() ?? "");
    }
  };

  return (
    <Modal title={mode === "generate" ? "Generate key" : "Import key file"} onClose={onClose}>
      <form
        className="editor"
        onSubmit={(e) => {
          e.preventDefault();
          submit();
        }}
      >
        {mode === "import" && (
          <div className="row">
            <button type="button" className="btn btn-sm" onClick={choose}>
              Choose file…
            </button>
            <span className="mono dim">{path ?? "No file chosen"}</span>
          </div>
        )}
        <label>
          Name
          <input required value={label} onChange={(e) => setLabel(e.target.value)} />
        </label>
        {mode === "generate" && (
          <label>
            Key type
            <select value={type} onChange={(e) => isKeyType(e.target.value) && setType(e.target.value)}>
              <option value="ed25519">Ed25519 (recommended)</option>
              <option value="rsa4096">RSA 4096</option>
              <option value="ecdsa256">ECDSA P-256</option>
            </select>
          </label>
        )}
        <label>
          {mode === "generate" ? "Passphrase (optional)" : "Passphrase (if the file has one)"}
          <input
            type="password"
            autoComplete="new-password"
            value={passphrase}
            onChange={(e) => setPassphrase(e.target.value)}
          />
        </label>
        {err && (
          <p role="alert" className="err">
            {err}
          </p>
        )}
        <div className="dlg-actions">
          <button type="button" className="btn" onClick={onClose}>
            Cancel
          </button>
          <button type="submit" className="btn btn-primary" disabled={mode === "import" && !path}>
            {mode === "generate" ? "Generate" : "Import"}
          </button>
        </div>
      </form>
    </Modal>
  );
}
