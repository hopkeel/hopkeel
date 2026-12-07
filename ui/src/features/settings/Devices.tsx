import { useEffect, useState } from "react";
import { commands, type DeviceDto, type KeyBundleDto, type ListedVaultDto } from "../../bindings";
import { copyText } from "../../app/clipboard";
import { Icon } from "../../app/icons";
import { ItemMenu, isMenuKey, useItemMenu, type MenuItem } from "../../app/ItemMenu";
import { errText, useHosts } from "../../state/hosts";
import { requestEditor, useUi } from "../../state/ui";
import { useShallow } from "zustand/react/shallow";
import { andList, RenameDevice, RevokeDevice } from "./DeviceDialogs";
import { Regenerate, UpdateRecovery } from "./Regenerate";
import { NearbySetting } from "./NearbySetting";
import "../vaults/members/members.css";
import "./devices.css";
import { MENU_ICON } from "../../app/menuIcons";

/** Revoke…'s reason on this device (P88). */
export const THIS_DEVICE = "This is the device you're using. Revoke it from another of your devices.";
const day = (secs: number) =>
  secs ? new Date(secs * 1000).toLocaleDateString(undefined, { month: "short", day: "numeric" }) : "—";

type Open = { kind: "rename" | "revoke"; d: DeviceDto } | { kind: "regenerate" } | null;

/** Settings › Devices (M3Devices A, M3Recovery 5): this person's devices with their key fingerprints, Add device,
 * Share my keys…, each device's Rename…, Copy fingerprint and Revoke…, and the recovery key's Regenerate…. The list
 * and the recovery section load on mount; a change here remounts them (their `key`) to load again. */
export function Devices() {
  const [rev, setRev] = useState(0);
  const [checkRev, setCheckRev] = useState(0);
  const [open, setOpen] = useState<Open>(null);
  const vaults = useHosts(useShallow((s) => s.vaults.map((v) => v.name)));
  // A recovery-key notice's Make new key… asks for the confirm: open it (adjusted during render), then clear it.
  const asked = useUi((s) =>
    s.settingsFocus === "devices" || s.settingsFocus === "regenerate" ? s.settingsFocus : null,
  );
  if (asked === "regenerate" && open?.kind !== "regenerate") setOpen({ kind: "regenerate" });
  useEffect(() => {
    if (asked) useUi.setState({ settingsFocus: null });
  }, [asked]);
  const reload = () => setRev((r) => r + 1);
  // The recovery check syncs the personal vault first: only on open and after Regenerate or an update.
  const recheck = () => setCheckRev((r) => r + 1);
  return (
    <section aria-label="Devices settings" className="set-page dv-page">
      <div className="set-head">
        <h2>Devices</h2>
        <button type="button" className="link-btn" onClick={() => requestEditor({ kind: "share" })}>
          Share my keys…
        </button>
        <button type="button" className="btn btn-sm btn-primary" onClick={() => requestEditor({ kind: "device" })}>
          <Icon name="add" />
          Add device
        </button>
      </div>
      <p className="set-note dv-lead">
        Each device has its own keys; private keys never leave it. A device you approve joins every vault you belong to
        {vaults.length ? `: ${andList(vaults)}` : ""}.
      </p>
      <DeviceTable key={rev} onOpen={setOpen} />
      <NearbySetting />
      <RecoveryKey key={checkRev} onRegenerate={() => setOpen({ kind: "regenerate" })} onUpdated={recheck} />
      {open?.kind === "rename" && <RenameDevice device={open.d} onClose={() => setOpen(null)} onDone={reload} />}
      {open?.kind === "revoke" && (
        <RevokeDevice
          device={open.d}
          vaults={vaults}
          onClose={() => setOpen(null)}
          onDone={reload}
          onRegenerate={() => setOpen({ kind: "regenerate" })}
        />
      )}
      {open?.kind === "regenerate" && (
        <Regenerate
          vaults={vaults.length}
          onClose={() => {
            setOpen(null);
            reload();
            recheck();
          }}
        />
      )}
    </section>
  );
}

/** The device list, loaded on mount (the page remounts it after a change). */
function DeviceTable({ onOpen }: Readonly<{ onOpen: (o: Open) => void }>) {
  const [devices, setDevices] = useState<DeviceDto[] | null>(null);
  const [err, setErr] = useState<string | null>(null);
  const menu = useItemMenu();
  const load = () =>
    commands.listDevices().then(
      (d) => setDevices(d),
      (e: unknown) => setErr(errText(e)),
    );
  useEffect(() => {
    let live = true;
    commands.listDevices().then(
      (d) => live && setDevices(d),
      (e: unknown) => live && setErr(errText(e)),
    );
    return () => {
      live = false;
    };
  }, []);
  const items = (d: DeviceDto): MenuItem[] => [
    { id: "rename", label: "Rename…", icon: MENU_ICON.rename, onClick: () => onOpen({ kind: "rename", d }) },
    {
      id: "copy",
      label: "Copy fingerprint",
      icon: MENU_ICON.copy,
      onClick: () => void copyText(d.fingerprint).catch(() => {}),
    },
    {
      id: "revoke",
      label: "Revoke…",
      icon: MENU_ICON.delete,
      danger: true,
      sep: true,
      ...(d.this ? { disabled: THIS_DEVICE } : {}),
      onClick: () => onOpen({ kind: "revoke", d }),
    },
  ];
  if (err)
    return (
      <p role="alert" className="err">
        {err}
      </p>
    );
  if (!devices) return null;
  return (
    <table className="m-t" aria-label="Devices">
      <thead>
        <tr>
          <th>Device</th>
          <th>Added</th>
          <th>Key fingerprint</th>
          <th>
            <span className="v-sronly">Actions</span>
          </th>
        </tr>
      </thead>
      <tbody>
        {devices.map((d) => (
          <tr
            key={d.id}
            onContextMenu={menu.onContextMenu(d.id)}
            onKeyDown={(e) => isMenuKey(e) && menu.onKey(d.id, e)}
          >
            <td>
              {d.name}
              {d.this && <span className="v-tag set-this dv-this">This device</span>}
              <MissingVaults d={d} onAdded={load} />
            </td>
            <td>{day(d.added)}</td>
            <td className="mono">{d.fingerprint}</td>
            <td className="m-act">
              <ItemMenu m={menu} id={d.id} items={items(d)} label={`More actions for ${d.name}`} />
            </td>
          </tr>
        ))}
      </tbody>
    </table>
  );
}

/** The team vaults a device is missing from (an Approve whose change never reached the server), each with Add. This
 * device can't add itself: another of the person's devices does. */
function MissingVaults({ d, onAdded }: Readonly<{ d: DeviceDto; onAdded: () => Promise<void> }>) {
  const [busy, setBusy] = useState<string | null>(null);
  const [err, setErr] = useState<string | null>(null);
  if (d.missing.length === 0) return null;
  const add = async (vaultId: string) => {
    setBusy(vaultId);
    setErr(null);
    try {
      await commands.addMyDevice(vaultId, d.id);
      await onAdded();
    } catch (e) {
      setErr(errText(e));
    } finally {
      setBusy(null);
    }
  };
  return (
    <span className="dv-missing">
      {d.missing.map((m) => (
        <span key={m.vault_id} className="warn-text small">
          Not in {m.name}
          {d.this ? (
            ": add it from another of your devices"
          ) : (
            <>
              {" · "}
              <button
                type="button"
                className="link-btn"
                disabled={busy !== null}
                aria-label={`Add ${d.name} to ${m.name}`}
                onClick={() => void add(m.vault_id)}
              >
                {busy === m.vault_id ? "Adding…" : "Add"}
              </button>
            </>
          )}
        </span>
      ))}
      {err && (
        <span role="alert" className="err small">
          {err}
        </span>
      )}
    </span>
  );
}

/** The recovery key's row and the vaults still on the previous key, checked on mount: the check syncs the personal
 * vault first (another device may have made the key), so the page remounts this only after Regenerate or an update. */
function RecoveryKey({ onRegenerate, onUpdated }: Readonly<{ onRegenerate: () => void; onUpdated: () => void }>) {
  const [mine, setMine] = useState<KeyBundleDto | null>(null);
  const [pending, setPending] = useState<ListedVaultDto[]>([]);
  const [check, setCheck] = useState<"running" | "done" | { err: string }>("running");
  useEffect(() => {
    let live = true;
    commands.myKeys().then(
      (b) => live && setMine(b),
      () => {}, // the fingerprint line stays empty; the page still works
    );
    commands.pendingRecoveryUpdates().then(
      (p) => live && (setPending(p), setCheck("done")),
      (e: unknown) => live && setCheck({ err: errText(e) }),
    );
    return () => {
      live = false;
    };
  }, []);
  return (
    <section aria-labelledby="dv-rk">
      <h3 id="dv-rk">Recovery key</h3>
      <div className="dv-rk">
        <span className="dv-rk-t">
          <span className="mono">{mine?.recovery ?? ""}</span>
          <span className="set-note">
            Reads everything your devices can, if you lose your passphrase or every device.
          </span>
        </span>
        <button type="button" className="btn btn-sm" onClick={onRegenerate}>
          Regenerate…
        </button>
      </div>
      {check === "running" && (
        <p role="status" className="set-note">
          Checking your vaults…
        </p>
      )}
      {typeof check === "object" && (
        <p role="alert" className="err small">
          Couldn't check your vaults' recovery keys: {check.err}
        </p>
      )}
      {pending.length > 0 && (
        <ul className="dv-rows" aria-label="Vaults on the old recovery key">
          {pending.map((p) => (
            <li key={p.id}>
              <Icon name="alert" />
              <span className="dv-rn">{p.name}</span>
              <span className="dv-rd dim small">Still on your previous recovery key.</span>
              <UpdateRecovery row={{ vault_id: p.id, name: p.name }} onDone={onUpdated} />
            </li>
          ))}
        </ul>
      )}
    </section>
  );
}
