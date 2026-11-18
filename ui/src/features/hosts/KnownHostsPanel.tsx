import { useCallback, useEffect, useState } from "react";
import { commands, type KnownHostSummary } from "../../bindings";
import { errText } from "../../state/hosts";
import { Confirm } from "./common";

/** Host keys saved in the vault ("Trust and save"), with a confirmed Delete. */
export function KnownHostsPanel() {
  const [list, setList] = useState<KnownHostSummary[] | null>(null);
  const [err, setErr] = useState<string | null>(null);
  const [del, setDel] = useState<KnownHostSummary | null>(null);
  const load = useCallback(
    () =>
      commands.listKnownHosts().then(
        (l) => {
          setList(l);
          setErr(null);
        },
        (e) => setErr(errText(e)),
      ),
    [],
  );
  useEffect(() => {
    void load();
  }, [load]);
  const addr = (k: KnownHostSummary) => (k.port === 22 ? k.host : `${k.host}:${k.port}`);

  return (
    <div className="keys">
      {err && (
        <p role="alert" className="err">
          {err}
        </p>
      )}
      <table aria-label="Known hosts" className="ht-list">
        <thead>
          <tr>
            <th>Host</th>
            <th>Port</th>
            <th>Key type</th>
            <th>Fingerprint</th>
            <th aria-label="Actions" />
          </tr>
        </thead>
        <tbody>
          {list?.map((k) => (
            <tr key={k.id} aria-label={addr(k)}>
              <td>
                <b>{k.host}</b>
              </td>
              <td>{k.port}</td>
              <td className="dim">{k.key_type}</td>
              <td className="mono">{k.fingerprint}</td>
              <td>
                <button className="btn btn-sm btn-danger" onClick={() => setDel(k)}>
                  Delete
                </button>
              </td>
            </tr>
          ))}
        </tbody>
      </table>
      {list?.length === 0 && (
        <p className="empty">No saved host keys. Keys are saved when you choose "Trust and save".</p>
      )}
      <p className="dim small">
        Keys in ~/.ssh/known_hosts are also trusted but not listed here; remove those with ssh-keygen -R.
      </p>
      {del && (
        <Confirm
          title={`Forget the key for ${addr(del)}?`}
          body="The next connection to this host asks you to verify its key again."
          action="Forget key"
          onClose={() => setDel(null)}
          onConfirm={async () => {
            try {
              await commands.deleteKnownHost(del.id);
            } catch (e) {
              return errText(e);
            }
            await load();
            return null;
          }}
        />
      )}
    </div>
  );
}
