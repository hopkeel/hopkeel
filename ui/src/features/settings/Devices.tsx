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
import "../vaults/members/members.css";
import "./devices.css";

/** Revoke…'s reason on this device (P88). */
export const THIS_DEVICE = "This is the device you're using. Revoke it from another of your devices.";
const day = (secs: number) =>
  secs ? new Date(secs * 1000).toLocaleDateString(undefined, { month: "short", day: "numeric" }) : "—";

type Open = { kind: "rename" | "revoke"; d: DeviceDto } | { kind: "regenerate" } | null;

/** Settings › Devices (M3Devices A, M3Recovery 5): this person's devices with their key fingerprints, Add device,
 * Share my keys…, each device's Rename…, Copy fingerprint and Revoke…, and the recovery key's Regenerate…. */
export function Devices() {
  const [devices, setDevices] = useState<DeviceDto[] | null>(null);
  const [mine, setMine] = useState<KeyBundleDto | null>(null);
  const [pending, setPending] = useState<ListedVaultDto[]>([]);
  const [err, setErr] = useState<string | null>(null);
  const [rev, setRev] = useState(0);
  const [open, setOpen] = useState<Open>(null);
  const vaults = useHosts(useShallow((s) => s.vaults.map((v) => v.name)));
  const menu = useItemMenu();
  // A recovery-key notice's Make new key… asks for the confirm: open it (adjusted during render), then clear it.
  const asked = useUi((s) =>
    s.settingsFocus === "devices" || s.settingsFocus === "regenerate" ? s.settingsFocus : null,
  );
  if (asked === "regenerate" && open?.kind !== "regenerate") setOpen({ kind: "regenerate" });
  useEffect(() => {
    if (asked) useUi.setState({ settingsFocus: null });
  }, [asked]);
  useEffect(() => {
    let live = true;
    commands.listDevices().then(
      (d) => live && (setDevices(d), setErr(null)),
      (e: unknown) => live && setErr(errText(e)),
    );
    commands.myKeys().then(
      (b) => live && setMine(b),
      () => {},
    );
    return () => {
      live = false;
    };
    // oxlint-disable-next-line react/exhaustive-effect-dependencies -- rev is the trigger: reload after a change here
  }, [rev]);
  const reload = () => setRev((r) => r + 1);
  // Vaults still on the previous recovery key. It syncs the personal vault first (another device may have made the
  // key), so it runs on open and after Regenerate or an update only, never after every dialog.
  const [checkRev, setCheckRev] = useState(0);
  const [check, setCheck] = useState<"running" | "done" | { err: string }>("running");
  useEffect(() => {
    let live = true;
    commands.pendingRecoveryUpdates().then(
      (p) => live && (setPending(p), setCheck("done")),
      (e: unknown) => live && setCheck({ err: errText(e) }),
    );
    return () => {
      live = false;
    };
    // oxlint-disable-next-line react/exhaustive-effect-dependencies -- checkRev is the trigger: re-check after Regenerate
  }, [checkRev]);
  const recheck = () => {
    setCheck("running");
    setCheckRev((r) => r + 1);
  };
  const items = (d: DeviceDto): MenuItem[] => [
    { id: "rename", label: "Rename…", onClick: () => setOpen({ kind: "rename", d }) },
    { id: "copy", label: "Copy fingerprint", onClick: () => void copyText(d.fingerprint).catch(() => {}) },
    {
      id: "revoke",
      label: "Revoke…",
      danger: true,
      sep: true,
      ...(d.this ? { disabled: THIS_DEVICE } : {}),
      onClick: () => setOpen({ kind: "revoke", d }),
    },
  ];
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
      {err && (
        <p role="alert" className="err">
          {err}
        </p>
      )}
      {devices && (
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
      )}
      <section aria-labelledby="dv-rk">
        <h3 id="dv-rk">Recovery key</h3>
        <div className="dv-rk">
          <span className="dv-rk-t">
            <span className="mono">{mine?.recovery ?? ""}</span>
            <span className="set-note">
              Reads everything your devices can, if you lose your passphrase or every device.
            </span>
          </span>
          <button type="button" className="btn btn-sm" onClick={() => setOpen({ kind: "regenerate" })}>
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
                <UpdateRecovery row={{ vault_id: p.id, name: p.name }} onDone={recheck} />
              </li>
            ))}
          </ul>
        )}
      </section>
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
