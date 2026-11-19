import { requestEditor, showEditor, useUi } from "../../state/ui";
import { Confirm } from "./common";
import { FolderSettingsEditor } from "./FolderSettingsEditor";
import { HostEditor } from "./HostEditor";
import { IdentityEditor } from "./IdentityEditor";

const close = () => requestEditor(null);
const closeSaved = () => showEditor(null);

/** Shell's one editor flyover (host, folder or identity), beside the panels so it stays open across tab switches. */
export function EditorFlyover() {
  const t = useUi((s) => s.editor);
  const seq = useUi((s) => s.editorSeq);
  const ask = useUi((s) => s.discardAsk);
  const dirty = useUi((s) => s.editorDirty);
  return (
    <>
      {t?.kind === "host" && (
        <HostEditor
          key={seq}
          hostId={t.id}
          folder={t.folder}
          section={t.section}
          onClose={close}
          onSaved={closeSaved}
        />
      )}
      {t?.kind === "folder" && (
        <FolderSettingsEditor key={seq} folder={t.folder} onClose={close} onSaved={closeSaved} />
      )}
      {t?.kind === "identity" && <IdentityEditor key={seq} identityId={t.id} onClose={close} onSaved={closeSaved} />}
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
