import { useCallback, useEffect, useState } from "react";
import { commands, type KnownHostSummary } from "../../bindings";
import { errText, useInView } from "../../state/hosts";
import { toast, toastFailed } from "../../app/toast";
import { knownHostEditItem, useEditScope } from "../../app/editTargets";
import { Confirm } from "./common";
import { ItemMenu, useItemMenu } from "../../app/ItemMenu";
import { MENU_ICON } from "../../app/menuIcons";

/** Host keys saved in the vault ("Trust and save"), with a confirmed Delete. */
export function KnownHostsPanel() {
  const [list, setList] = useState<KnownHostSummary[] | null>(null);
  const [err, setErr] = useState<string | null>(null);
  const [del, setDel] = useState<KnownHostSummary | null>(null);
  // A row's Delete button as its context menu (A-09); Shift+F10 from the button opens it.
  const menu = useItemMenu();
  // The one host in view that a key belongs to: its row's "Edit host <name>…" (owner, 2026-12-05).
  const inView = useInView();
  useEditScope();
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
            <tr
              key={k.id}
              aria-label={addr(k)}
              onContextMenu={menu.onContextMenu(k.id)}
              onKeyDown={(e) => void menu.onKey(k.id, e)}
            >
              <td>
                <b>{k.host}</b>
              </td>
              <td>{k.port}</td>
              <td className="dim">{k.key_type}</td>
              <td className="mono">{k.fingerprint}</td>
              <td>
                <button className="btn btn-sm btn-danger" onClick={() => setDel(k)}>
                  Delete…
                </button>
                <ItemMenu
                  m={menu}
                  id={k.id}
                  items={[
                    ...(menu.openFor === k.id ? knownHostEditItem(k.host, k.port, inView) : []),
                    {
                      id: "delete",
                      label: "Delete…",
                      icon: MENU_ICON.delete,
                      danger: true,
                      sep: menu.openFor === k.id,
                      onClick: () => setDel(k),
                    },
                  ]}
                  menuLabel={`Actions for ${addr(k)}`}
                />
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
              return toastFailed(`Couldn't remove the key for ${addr(del)}`, e);
            }
            toast(`Removed the key for ${addr(del)}`);
            await load();
            return null;
          }}
        />
      )}
    </div>
  );
}
