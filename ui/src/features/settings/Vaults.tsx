import { useEffect, useState } from "react";
import { commands } from "../../bindings";
import { ItemMenu, useItemMenu } from "../../app/ItemMenu";
import { Icon } from "../../app/icons";
import { useHosts } from "../../state/hosts";
import { toast, toastFailed } from "../../app/toast";
import { Confirm } from "../hosts/common";
import { requestEditor, useUi } from "../../state/ui";
import { Dot } from "../vaults/Dot";
import { INTERVALS, setSyncSettings, useSyncSettings } from "../vaults/syncSettings";
import { footerRow } from "../vaults/syncRow";
import { personalMenuItems, vaultMenuItems } from "../vaults/vaultActions";
import { useNow, useSync } from "../vaults/sync";

const ROLE = { owner: "Owner", admin: "Admin", member: "Member" } as const;

/** Settings › Vaults (M3PersonalRemote): every vault with its remote and sync state, and the device's sync settings. */
export function Vaults() {
  const vaults = useHosts((s) => s.vaults);
  const running = useSync((s) => s.running);
  const lastAt = useSync((s) => s.lastAt);
  const every = useSyncSettings((s) => s.interval_min);
  const onFocus = useSyncSettings((s) => s.on_focus);
  const now = useNow();
  const menu = useItemMenu();
  const refresh = useHosts((s) => s.refresh);
  const [removing, setRemoving] = useState<string | null>(null);
  // "Sync settings…" lands here: the request is answered by being on this page.
  const wanted = useUi((s) => s.settingsFocus === "vaults");
  useEffect(() => {
    if (wanted) useUi.setState({ settingsFocus: null });
  }, [wanted]);
  return (
    <section aria-label="Vaults" className="set-page">
      <div className="set-ph">
        <h2>Vaults</h2>
        <button
          type="button"
          className="btn btn-primary"
          onClick={() => requestEditor({ kind: "vault", mode: "clone" })}
        >
          <Icon name="add" />
          Add team vault
        </button>
      </div>
      <table className="set-vt">
        <thead>
          <tr>
            <th>Vault</th>
            <th>Repository</th>
            <th>You</th>
            <th>Sync</th>
            <th>
              <span className="sr">Actions</span>
            </th>
          </tr>
        </thead>
        <tbody>
          {vaults.map((v) => {
            const row = footerRow(v, {
              now,
              running: !!running[v.id],
              ...(lastAt[v.id] ? { lastAt: lastAt[v.id] } : {}),
            });
            return (
              <tr key={v.id}>
                <td>
                  <b>{v.name}</b>
                </td>
                <td>{v.remote ? <span className="v-fp">{v.remote}</span> : <span className="dim">None</span>}</td>
                <td>{ROLE[v.role]}</td>
                <td>
                  <span className="v-srs">
                    {row.kind === "quiet" ? (
                      <Dot dot={row.dot} />
                    ) : row.tone === "danger" ? (
                      <Dot dot="fail" />
                    ) : (
                      <Icon name="alert" size={14} />
                    )}
                    <span className="v-srt">{row.kind === "quiet" ? row.label : row.title}</span>
                    {row.kind === "quiet" && row.dot === "ok" && row.detail && (
                      <span className="v-srd">· {row.detail}</span>
                    )}
                  </span>
                </td>
                <td>
                  <ItemMenu
                    m={menu}
                    id={v.id}
                    items={v.role === "owner" ? personalMenuItems(v, () => setRemoving(v.name)) : vaultMenuItems(v)}
                    label={`More actions for ${v.name}`}
                    title="More actions"
                  />
                </td>
              </tr>
            );
          })}
        </tbody>
      </table>
      <div>
        <h3>Sync</h3>
        <div className="set-row">
          <div className="set-text">
            <label className="set-label" htmlFor="set-sync-every">
              Sync every
            </label>
            <span className="set-note">Get, verify and send each vault with a repository.</span>
          </div>
          <select
            id="set-sync-every"
            className="ext-inp ext-select"
            value={String(every)}
            onChange={(e) => setSyncSettings({ interval_min: Number(e.target.value) })}
          >
            {INTERVALS.map((m) => (
              <option key={m} value={String(m)}>
                {m} {m === 1 ? "minute" : "minutes"}
              </option>
            ))}
          </select>
        </div>
        <div className="set-row">
          <div className="set-text">
            <span className="set-label">Sync when Hopkeel comes to the front</span>
            <span className="set-note">Skipped if it synced less than a minute ago.</span>
          </div>
          <button
            type="button"
            className="set-switch"
            role="switch"
            aria-checked={onFocus}
            aria-label="Sync when Hopkeel comes to the front"
            onClick={() => setSyncSettings({ on_focus: !onFocus })}
          />
        </div>
        <span className="set-note">Offline is normal: changes wait on this computer.</span>
      </div>
      {removing !== null && (
        <Confirm
          title={`Disconnect ${removing} from its repository?`}
          body="Your vault stays on this computer and nothing in the repository is changed."
          action="Disconnect"
          tone="primary"
          onConfirm={async () => {
            try {
              await commands.removePersonalRemote(true);
            } catch (e) {
              return toastFailed("Couldn't remove the repository", e);
            }
            toast("Removed the repository");
            await refresh();
            return null;
          }}
          onClose={() => setRemoving(null)}
        />
      )}
    </section>
  );
}
