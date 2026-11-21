import { useEffect } from "react";
import { useHosts } from "../../state/hosts";
import { markEditorGone, requestEditor, showEditor, useUi } from "../../state/ui";
import { Confirm } from "./common";
import { FolderSettingsEditor } from "./FolderSettingsEditor";
import { HostEditor } from "./HostEditor";
import { AddVault } from "../vaults/AddVault";
import { AddRemote } from "../settings/AddRemote";
import { IdentityEditor } from "./IdentityEditor";

const close = () => requestEditor(null);
const closeSaved = () => showEditor(null);

/** Shell's one editor flyover (host, folder or identity), beside the panels so it stays open across tab switches. */
export function EditorFlyover() {
  const t = useUi((s) => s.editor);
  const seq = useUi((s) => s.editorSeq);
  const ask = useUi((s) => s.discardAsk);
  const dirty = useUi((s) => s.editorDirty);
  // A host or identity deleted under its editor (from the list, or dropped by a vault reload): Save would re-create it.
  useEffect(() => {
    const check = () => {
      const e = useUi.getState().editor;
      const h = useHosts.getState();
      if (
        !h.loaded ||
        useUi.getState().editorGone ||
        !e ||
        e.kind === "folder" ||
        e.kind === "vault" ||
        e.kind === "remote" ||
        !e.id
      )
        return;
      const list: readonly { id: string }[] = e.kind === "host" ? h.hosts : h.identities;
      if (!list.some((x) => x.id === e.id))
        markEditorGone(e.kind === "host" ? "This host was deleted" : "This identity was deleted");
    };
    const offHosts = useHosts.subscribe(check);
    const offUi = useUi.subscribe((s, prev) => s.editor !== prev.editor && check());
    return () => {
      offHosts();
      offUi();
    };
  }, []);
  return (
    <>
      {t?.kind === "host" && (
        <HostEditor
          key={seq}
          hostId={t.id}
          folder={t.folder}
          vaultId={t.vaultId}
          section={t.section}
          onClose={close}
          onSaved={closeSaved}
        />
      )}
      {t?.kind === "folder" && (
        <FolderSettingsEditor key={seq} folder={t.folder} vaultId={t.vaultId} onClose={close} onSaved={closeSaved} />
      )}
      {t?.kind === "vault" && <AddVault key={seq} mode={t.mode} onClose={closeSaved} />}
      {t?.kind === "remote" && <AddRemote key={seq} onClose={closeSaved} />}
      {t?.kind === "identity" && <IdentityEditor key={seq} target={t} onClose={close} onSaved={closeSaved} />}
      {ask && (
        <Confirm
          title={`Discard your changes to ${dirty ?? "this editor"}?`}
          body="They haven't been saved."
          action="Discard"
          cancel="Keep editing"
          onConfirm={async () => {
            showEditor(ask.next);
            return null;
          }}
          onClose={() => useUi.setState({ discardAsk: null })}
        />
      )}
    </>
  );
}
