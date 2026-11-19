import { commands } from "../../bindings";
import { useSessions } from "../../state/sessions";
import { Confirm } from "../hosts/common";
import { liveTransfers, useFiles } from "./useSftp";

/** P24: a tab is about to close with Files transfers still live. Mounted once in the shell. */
export function CloseConfirm({ onClose }: { onClose: (tabId: string) => void }) {
  const tabId = useFiles((s) => s.closing);
  const n = useFiles((s) => (s.closing ? liveTransfers(s.rows, s.closing).length : 0));
  const title = useSessions((s) => (tabId ? (s.sessions[tabId]?.title ?? "") : ""));
  if (!tabId) return null;
  const dismiss = () => useFiles.setState({ closing: null });
  return (
    <Confirm
      title={`Close ${title} and stop ${n} ${n === 1 ? "transfer" : "transfers"}?`}
      body="Partial files are kept."
      action="Close and stop"
      onConfirm={async () => {
        const ids = liveTransfers(useFiles.getState().rows, tabId).map((r) => r.id);
        // Each is stopped through the transfer commands; one already gone is not a reason to keep the tab open.
        await Promise.all(ids.map((id) => commands.transferCancel(id).catch(() => null)));
        onClose(tabId);
        return null;
      }}
      onClose={dismiss}
    />
  );
}

/** True when closing the tab must ask first (its Files transfers are still live): the ask is then raised. */
export function askBeforeClose(tabId: string) {
  if (!liveTransfers(useFiles.getState().rows, tabId).length) return false;
  useFiles.setState({ closing: tabId });
  return true;
}
