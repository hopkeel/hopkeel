import { useEffect } from "react";
import { useHosts } from "../../state/hosts";
import { markEditorGone, requestEditor, showEditor, useUi } from "../../state/ui";
import { Confirm } from "./common";
import { FolderSettingsEditor } from "./FolderSettingsEditor";
import { HostEditor } from "./HostEditor";
import { AddVault } from "../vaults/AddVault";
import { AddRemote } from "../settings/AddRemote";
import { AddServer } from "../remote/AddServer";
import { PasswordSignIn } from "../remote/PasswordSignIn";
import { IdentityEditor } from "./IdentityEditor";
import { AddPerson } from "../vaults/members/AddPerson";
import { Invite } from "../vaults/members/Invite";
import { JoinVault, dropJoinPrefill } from "../vaults/join/JoinVault";
import { ShareKeys } from "../settings/ShareKeys";
import { AddDevice } from "../settings/AddDevice";
import { ReplaceDevices } from "../vaults/members/ReplaceDevices";
import { ResolveConflict } from "../vaults/conflicts/ResolveConflict";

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
      if (!h.loaded || useUi.getState().editorGone || !e || (e.kind !== "host" && e.kind !== "identity") || !e.id)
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
      {t?.kind === "person" && <AddPerson key={seq} vaultId={t.vaultId} onClose={closeSaved} />}
      {t?.kind === "invite" && <Invite key={seq} vaultId={t.vaultId} onClose={closeSaved} />}
      {t?.kind === "join" && <JoinVault key={seq} onClose={closeSaved} />}
      {t?.kind === "share" && <ShareKeys key={seq} onClose={closeSaved} />}
      {t?.kind === "device" && <AddDevice key={seq} onClose={closeSaved} />}
      {t?.kind === "guac-add" && <AddServer key={seq} onClose={closeSaved} />}
      {t?.kind === "guac-signin" && (
        <PasswordSignIn key={seq} serverId={t.serverId} fields={t.fields} onClose={closeSaved} />
      )}
      {t?.kind === "replace" && (
        <ReplaceDevices key={seq} vaultId={t.vaultId} person={t.person} name={t.name} onClose={closeSaved} />
      )}
      {t?.kind === "conflict" && <ResolveConflict key={seq} vaultId={t.vaultId} path={t.path} onClose={closeSaved} />}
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
          onClose={() => {
            // Kept editing: a join link's invite text waiting for this flyover goes.
            if (ask.next?.kind === "join") dropJoinPrefill();
            useUi.setState({ discardAsk: null });
          }}
        />
      )}
    </>
  );
}
