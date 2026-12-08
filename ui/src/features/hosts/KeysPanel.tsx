import { useEffect, useState } from "react";
import { copyText } from "../../app/clipboard";
import { identityEditItem } from "../../app/editTargets";
import { useUi } from "../../state/ui";
import { commands, type ImportReportDto, type KeySummary, type KeyType } from "../../bindings";
import {
  createVaultId,
  attempt,
  errText,
  mutate,
  personalVaultId,
  useCreateTarget,
  useCreateVault,
  useHosts,
  useInView,
} from "../../state/hosts";
import { useFirstSecret, type FirstSecretAnswer } from "../vaults/FirstSecret";
import { outcome } from "../../app/toast";
import { Confirm, Modal, SavedIn, isKeyType, pickFile } from "./common";
import { ReportView } from "./ImportDialog";
import { InstallKeyDialog } from "./InstallKeyDialog";
import { RotateKeyDialog } from "./RotateKeyDialog";
import { Icon, IconButton } from "../../app/icons";
import { InlineRename } from "../../app/InlineRename";
import { ItemMenu, useItemMenu, type MenuItem } from "../../app/ItemMenu";
import { MENU_ICON } from "../../app/menuIcons";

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

type KeyDialog = "rotate" | "install" | "pass" | "delete";

/** A key's actions, for the detail's ⋯ menu and the key row's context menu alike; a greyed item says why (P88). */
function keyItems(k: KeySummary, usedBy: readonly string[], open: (d: KeyDialog) => void): MenuItem[] {
  const inUse =
    usedBy.length === 1
      ? `Can't delete while identity ${usedBy[0]} uses it.`
      : `Can't delete while identities ${usedBy.join(", ")} use it.`;
  return [
    {
      id: "rotate",
      label: "Rotate…",
      icon: MENU_ICON.none,
      disabled: k.hosts === 0 ? "No host signs in with this key, so there is nothing to rotate." : undefined,
      onClick: () => open("rotate"),
    },
    { id: "pass", label: "Change passphrase…", icon: MENU_ICON.none, onClick: () => open("pass") },
    // One identity signs in with it: its editor is one click away (owner, 2026-12-05).
    ...identityEditItem(k.used_by.length === 1 ? k.used_by[0] : undefined),
    {
      id: "delete",
      label: "Delete…",
      icon: MENU_ICON.delete,
      danger: true,
      sep: true,
      disabled: usedBy.length ? inUse : undefined,
      onClick: () => open("delete"),
    },
  ];
}

/** Keychain › Keys: table, detail pane, generate and import. Private keys never reach the UI. */
export function KeysPanel() {
  const inView = useInView();
  const keys = useHosts((s) => s.keys).filter(inView);
  const identities = useHosts((s) => s.identities);
  const { block: createBlock } = useCreateVault();
  const block = createBlock;
  const [selId, setSelId] = useState<string | null>(null);
  const [dialog, setDialog] = useState<"generate" | "import" | null>(null);
  const [report, setReport] = useState<ImportReportDto | null>(null);
  const [err, setErr] = useState<string | null>(null);
  // A key's dialogs, opened from its detail or its row's context menu.
  const [dlg, setDlg] = useState<{ d: KeyDialog; id: string } | null>(null);
  const menu = useItemMenu();
  const sel = keys.find((k) => k.id === selId) ?? null;
  // "Edit key…" from elsewhere (a credential to rotate, a change): select it, then the request is done.
  const asked = useUi((s) => (s.itemFocus?.kind === "key" ? s.itemFocus : null));
  const [took, setTook] = useState<typeof asked>(null);
  if (asked && asked !== took) {
    setTook(asked);
    setSelId(asked.id);
  }
  useEffect(() => {
    if (asked) useUi.setState({ itemFocus: null });
  }, [asked]);
  const usedBy = (k: KeySummary) =>
    k.used_by.map((id) => identities.find((i) => i.id === id)?.label ?? "unknown identity");
  const opener = (id: string) => (d: KeyDialog) => setDlg({ d, id });
  // The last key whose menu opened: the menu stays mounted after it closes, so its exit motion plays (as FolderTree).
  const [lastId, setLastId] = useState<string | null>(null);
  if (menu.openFor && menu.openFor !== lastId) setLastId(menu.openFor);
  const menuKey = keys.find((k) => k.id === lastId);
  const dlgKey = keys.find((k) => k.id === dlg?.id);
  const closeDlg = () => setDlg(null);

  // Keys from ~/.ssh are secrets too: the first ones in a team vault ask who can open them (owner R2 D2).
  const first = useFirstSecret();
  async function importDir() {
    setErr(null);
    const vaultId = createVaultId();
    if (!vaultId) return setErr("Choose a vault");
    try {
      const answer = await first.ask({ vaultId, name: "keys from ~/.ssh" });
      if (answer === "cancel") return;
      setReport(await commands.importSshDir(answer === "personal" ? personalVaultId() : vaultId));
      first.confirmed(vaultId);
    } catch (e) {
      setErr(errText(e));
    }
    await useHosts.getState().refresh();
  }

  return (
    <div className="keys">
      {/* The Keychain's "New …" sits first, under the title on the left (board OwnerVaultTab C). */}
      <div className="toolbar kc-new">
        <button
          className="btn btn-sm btn-primary"
          disabled={!!block}
          title={block ?? undefined}
          onClick={() => setDialog("generate")}
        >
          <Icon name="add" />
          New key
        </button>
        <button className="btn btn-sm" disabled={!!block} title={block ?? undefined} onClick={importDir}>
          Import from ~/.ssh
        </button>
        <button
          className="btn btn-sm"
          disabled={!!block}
          title={block ?? undefined}
          onClick={() => setDialog("import")}
        >
          Import file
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
                    onContextMenu={(e) => {
                      // A-09: the row right-clicked is selected first.
                      setSelId(k.id);
                      menu.onContextMenu(k.id)(e);
                    }}
                    onKeyDown={(e) => {
                      if (menu.onKey(k.id, e)) setSelId(k.id);
                      else if (e.key === "Enter" || e.key === " ") {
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
        {sel && <KeyDetail key={sel.id} k={sel} usedBy={usedBy(sel)} onDialog={opener(sel.id)} />}
      </div>
      {menuKey && (
        <ItemMenu
          m={menu}
          id={menuKey.id}
          items={keyItems(menuKey, usedBy(menuKey), opener(menuKey.id))}
          menuLabel={`Actions for key ${menuKey.label}`}
        />
      )}
      {dlgKey && dlg?.d === "pass" && <PassphraseDialog k={dlgKey} onClose={closeDlg} />}
      {dlgKey && dlg?.d === "install" && <InstallKeyDialog k={dlgKey} onClose={closeDlg} />}
      {dlgKey && dlg?.d === "rotate" && <RotateKeyDialog k={dlgKey} onClose={closeDlg} />}
      {dlgKey && dlg?.d === "delete" && (
        <Confirm
          title={`Delete ${dlgKey.label}?`}
          body="The private key is removed from the vault. Servers that only trust this key will refuse you."
          action="Delete key"
          typed={dlgKey.label}
          onClose={closeDlg}
          onConfirm={async () => {
            const e = outcome(
              await attempt(() => commands.deleteKey(dlgKey.id)),
              `Deleted ${dlgKey.label}`,
              `Couldn't delete ${dlgKey.label}`,
            );
            if (!e && selId === dlgKey.id) setSelId(null);
            return e;
          }}
        />
      )}
      {dialog && <NewKeyDialog mode={dialog} onClose={() => setDialog(null)} onCreated={setSelId} />}
      {first.dialog}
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

function KeyDetail({ k, usedBy, onDialog }: { k: KeySummary; usedBy: string[]; onDialog: (d: KeyDialog) => void }) {
  const [pub, setPub] = useState("");
  const [note, setNote] = useState("");
  const [err, setErr] = useState<string | null>(null);
  const menu = useItemMenu();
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
          <InlineRename
            name={k.label}
            kind="key"
            onSave={async (next) =>
              outcome(
                await attempt(() => commands.renameKey(k.id, next)),
                `Renamed ${k.label} to ${next}`,
                `Couldn't rename ${k.label}`,
              )
            }
          />
        </h3>
        {/* The detail header's ⋯ (A-08 More actions): the same list as the key row's context menu. */}
        <ItemMenu m={menu} items={keyItems(k, usedBy, onDialog)} label={`More actions for key ${k.label}`} />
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
        <button className="btn btn-sm" onClick={() => onDialog("install")}>
          Install on hosts…
        </button>
      </div>
      {err && (
        <p role="alert" className="err">
          {err}
        </p>
      )}
    </section>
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
          const r = outcome(
            await attempt(() => commands.changeKeyPassphrase(k.id, pass.old || null, pass.next || null)),
            `Changed the passphrase of ${k.label}`,
            `Couldn't change the passphrase of ${k.label}`,
          );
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

/** Generate or import a key into the open vault; the first secret in a team vault asks who can open it first. */
export function NewKeyDialog({
  mode,
  onClose,
  onCreated,
}: {
  mode: "generate" | "import";
  onClose: () => void;
  onCreated: (id: string) => void;
}) {
  // Taken when the dialog opened: a vault switch meanwhile never moves the save (owner R1 review F1).
  const { id: vaultId, block } = useCreateTarget();
  const [label, setLabel] = useState("");
  const [type, setType] = useState<KeyType>("ed25519");
  const [path, setPath] = useState<string | null>(null);
  const [passphrase, setPassphrase] = useState("");
  const [err, setErr] = useState<string | null>(null);

  const first = useFirstSecret();

  async function submit() {
    if (!vaultId) return setErr("Choose a vault");
    let answer: FirstSecretAnswer;
    try {
      answer = await first.ask({ vaultId, name: label });
    } catch (x) {
      return setErr(errText(x));
    }
    if (answer === "cancel") return;
    const into = answer === "personal" ? personalVaultId() : vaultId;
    let id = "";
    const e = await mutate(async () => {
      const k =
        mode === "generate"
          ? await commands.generateKey(label, type, passphrase || null, into)
          : await commands.importKey(label, null, path, passphrase || null, into);
      id = k.id;
    });
    setPassphrase("");
    if (e) return setErr(e);
    first.confirmed(vaultId);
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
        <SavedIn id={vaultId} />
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
          <button
            type="submit"
            className="btn btn-primary"
            disabled={(mode === "import" && !path) || !!block}
            title={block ?? undefined}
          >
            {mode === "generate" ? "Generate" : "Import"}
          </button>
        </div>
      </form>
      {first.dialog}
    </Modal>
  );
}
