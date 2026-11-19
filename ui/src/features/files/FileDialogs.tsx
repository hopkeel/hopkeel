import { commands, type RemoteEntryDto } from "../../bindings";
import { errText } from "../../state/hosts";
import { Confirm } from "../hosts/common";
import { ChmodDialog } from "./ChmodDialog";
import { NameDialog } from "./NameDialog";
import type { RowAction } from "./RowMenu";
import { startEdit } from "./useEdits";
import { joinPath, parentOf, refresh, setFiles, startTransfer } from "./useSftp";
import { remoteText } from "../../app/remoteText";

export type Dialog =
  | { kind: "mkdir" }
  | { kind: "rename"; e: RemoteEntryDto }
  | { kind: "chmod"; e: RemoteEntryDto }
  | { kind: "delete"; list: RemoteEntryDto[] };

export const CLOSED = "The connection closed; reopen Files";
/** Runs a change on the server, then lists the folder again; returns the error to show, or null. */
const run = async (tabId: string, f: () => Promise<unknown>) => {
  try {
    await f();
    return null;
  } catch (e) {
    return errText(e);
  } finally {
    refresh(tabId);
  }
};

async function pick(directory: boolean): Promise<string[]> {
  const { open } = await import("@tauri-apps/plugin-dialog");
  const r = await open({ title: directory ? "Download to" : "Upload", directory, multiple: !directory });
  return r === null ? [] : Array.isArray(r) ? r : [r];
}

/** The view's file operations, for one SFTP session and the current folder. */
/** `who` names the host, for a conflict's question. */
export function useFileOps(tabId: string, id: string | null, path: string | null, who: string) {
  const upload = (paths: string[]) => void (id && path && startTransfer(tabId, id, "Up", paths, path, who));
  // The session went away under an open dialog: say so rather than close as if it worked.
  const need = (f: (id: string) => Promise<unknown>) =>
    id && path ? run(tabId, () => f(id)) : Promise.resolve(CLOSED);
  // A dialog that fails to open says so in the strip, like a refused transfer.
  const failed = (e: unknown) => setFiles(tabId, { note: errText(e) });
  const download = (list: RemoteEntryDto[]) =>
    void pick(true).then(([dir]) => {
      if (id && dir)
        void startTransfer(
          tabId,
          id,
          "Down",
          list.map((e) => e.path),
          dir,
          who,
        );
    }, failed);
  return {
    upload,
    download,
    pickUpload: () =>
      void pick(false).then((paths) => {
        if (paths.length) upload(paths);
      }, failed),
    mkdir: (name: string) => need((x) => commands.sftpMkdir(x, joinPath(path ?? "/", name))),
    rename: (e: RemoteEntryDto, name: string) =>
      need((x) => commands.sftpRename(x, e.path, joinPath(parentOf(e.path), name))),
    chmod: (e: RemoteEntryDto, mode: number) => need((x) => commands.sftpChmod(x, e.path, mode)),
    // One after another, so the first failure stops the rest and is the one shown.
    remove: (list: RemoteEntryDto[]) =>
      need(async (x) => {
        for (const e of list) await commands.sftpRemove(x, e.path, e.kind.type === "Dir");
      }),
    act: (a: RowAction, list: RemoteEntryDto[], show: (d: Dialog) => void) => {
      const [e] = list;
      if (!e) return;
      if (a === "download") download(list);
      else if (a === "edit") void (id && startEdit(tabId, id, e));
      else if (a === "copy") void navigator.clipboard?.writeText(e.path).catch(() => {});
      else if (a === "delete") show({ kind: "delete", list });
      else show({ kind: a, e });
    },
  };
}
type Ops = ReturnType<typeof useFileOps>;

const deleteText = (list: RemoteEntryDto[]) => {
  const one = list.length === 1 ? list[0] : undefined;
  if (one)
    return {
      title: `Delete ${remoteText(one.name)}?`,
      body:
        one.kind.type === "Dir"
          ? "The folder and everything in it will be deleted from the server."
          : "It will be deleted from the server.",
    };
  const names = list.slice(0, 3).map((e) => remoteText(e.name));
  const more = list.length > 3 ? ` and ${list.length - 3} more` : "";
  return {
    title: `Delete ${list.length} items?`,
    body: `${names.join(", ")}${more} will be deleted from the server, with everything inside any folders.`,
  };
};

export function FileDialogs({ dialog: d, ops, onClose }: { dialog: Dialog | null; ops: Ops; onClose: () => void }) {
  if (!d) return null;
  switch (d.kind) {
    case "mkdir":
      return <NameDialog title="New folder" action="Create" onSubmit={ops.mkdir} onClose={onClose} />;
    case "rename":
      return (
        <NameDialog
          title={`Rename ${remoteText(d.e.name)}`}
          action="Rename"
          initial={d.e.name}
          onSubmit={(n) => ops.rename(d.e, n)}
          onClose={onClose}
        />
      );
    case "chmod":
      return (
        <ChmodDialog name={remoteText(d.e.name)} mode={d.e.mode} onApply={(m) => ops.chmod(d.e, m)} onClose={onClose} />
      );
    case "delete":
      return (
        <Confirm
          actionsClass="fv-dlg-actions"
          {...deleteText(d.list)}
          action="Delete"
          onConfirm={() => ops.remove(d.list)}
          onClose={onClose}
        />
      );
  }
}
