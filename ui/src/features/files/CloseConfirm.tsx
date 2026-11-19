import { useRef, useState } from "react";
import { commands } from "../../bindings";
import { useSessions } from "../../state/sessions";
import { useFocused } from "../panes/panes";
import { Confirm } from "../hosts/common";
import { pruneEdits, stopEdit, tabEdits, useEdits } from "./useEdits";
import { CANCEL_NOTE, liveTransfers, useFiles } from "./useSftp";
import { remoteText } from "../../app/remoteText";

const plural = (n: number, one: string) => `${n} ${one}${n === 1 ? "" : "s"}`;
/** "stop 2 transfers", "stop 1 edit" or "stop 2 transfers and 1 edit". */
const what = (t: number, e: number) =>
  [t && plural(t, "transfer"), e && plural(e, "edit")].filter(Boolean).join(" and ");

/** P24: a tab is about to close with Files transfers or edits still live. Mounted once in the shell. */
export function CloseConfirm({ onClose }: { onClose: (tabId: string) => void }) {
  const tabId = useFiles((s) => s.closing);
  const n = useFiles((s) => (s.closing ? liveTransfers(s.rows, s.closing).length : 0));
  const rows = useEdits((s) => s.rows);
  const m = tabId ? Object.values(rows).filter((r) => r.tabId === tabId).length : 0;
  const pane = useFocused(tabId ?? "");
  const title = useSessions((s) => (pane ? (s.sessions[pane]?.title ?? "") : ""));
  // Edits whose changes could not be saved: asked about before the tab closes (P27).
  // Bound to the tab that asked: another tab closing meanwhile never acts on these rows.
  const [unsaved, setUnsaved] = useState<{ tab: string; keys: string[] } | null>(null);
  const handOver = useRef(false);
  if (!tabId) return null;
  const dismiss = () => {
    setUnsaved(null);
    useFiles.setState({ closing: null });
  };
  const close = (tab: string) => {
    pruneEdits(tab);
    onClose(tab);
  };
  if (unsaved) {
    const names = unsaved.keys.map((k) => remoteText(rows[k]?.name ?? "")).filter(Boolean);
    return (
      <Confirm
        actionsClass="fv-dlg-actions"
        title={`Discard your unsaved changes to ${names.join(", ")}?`}
        action="Discard"
        cancel="Keep editing"
        onConfirm={async () => {
          const errs = (await Promise.all(unsaved.keys.map((k) => stopEdit(k, true)))).filter((r) => r !== "ok");
          if (errs.length) return errs[0] ?? null;
          close(unsaved.tab);
          return null;
        }}
        onClose={dismiss}
      />
    );
  }
  return (
    <Confirm
      actionsClass="fv-dlg-actions"
      title={`Close ${title} and stop ${what(n, m)}?`}
      body={n ? CANCEL_NOTE : undefined}
      action="Close and stop"
      onConfirm={async () => {
        const ids = liveTransfers(useFiles.getState().rows, tabId).map((r) => r.id);
        // Each is stopped through the transfer commands; one already gone is not a reason to keep the tab open.
        await Promise.all(ids.map((id) => commands.transferCancel(id).catch(() => null)));
        const left: string[] = [];
        for (const [k] of tabEdits(tabId)) {
          const r = await stopEdit(k);
          if (r === "unsaved") left.push(k);
          else if (r !== "ok") return r;
        }
        if (left.length) {
          handOver.current = true;
          setUnsaved({ tab: tabId, keys: left });
          return null;
        }
        close(tabId);
        return null;
      }}
      onClose={() => {
        // The unsaved question takes over this dialog's place; anything else ends the ask.
        if (handOver.current) handOver.current = false;
        else dismiss();
      }}
    />
  );
}

/** True when closing the tab must ask first (transfers or edits still live): the ask is then raised. */
export function askBeforeClose(tabId: string) {
  // One close question at a time: while it is open, another tab's close waits for it.
  if (useFiles.getState().closing) return true;
  if (!liveTransfers(useFiles.getState().rows, tabId).length && !tabEdits(tabId).length) return false;
  useFiles.setState({ closing: tabId });
  return true;
}
