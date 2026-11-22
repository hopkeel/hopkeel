import type { CopyToVaultDto } from "../../bindings";
import { IconButton } from "../../app/icons";
import { useHosts } from "../../state/hosts";
import { showVault } from "../vaults/store";
import type { CopyMove } from "./clipboard";
import { n, notCopiedText, pickedHosts, type Along } from "./copyMoveText";

/** A copy or move between vaults that went through: for the result line (D1). */
export type CopyMoveDone = {
  mode: CopyMove["mode"];
  to: string;
  /** The source vault's name. */
  from: string;
  dto: CopyToVaultDto;
  along: readonly Along[];
};

/**
 * D1: the outcome, announced (A-05) and kept until dismissed: where they went, what came along or was left out, that the
 * originals stay until the copy is sent (a move into a team vault), and how many changes wait to be sent there (live:
 * it goes once they are sent). A move whose originals couldn't be removed says so instead, as an alert.
 */
export function CopyMoveResult({ done, onDismiss }: { done: CopyMoveDone; onDismiss: () => void }) {
  const v = useHosts((s) => s.vaults.find((x) => x.id === done.to));
  const name = v?.name ?? "the other vault";
  const ready = v?.ready_to_send ?? 0;
  const { dto, along } = done;
  const left = dto.not_copied.map(notCopiedText);
  const text = dto.kept
    ? dto.kept
    : `${done.mode === "move" ? "Moved" : "Copied"} ${n(pickedHosts(dto, along), "host")} to ${name}.` +
      (along.length ? ` Copied ${along.map((a) => a.label).join(", ")} there too.` : "") +
      (dto.deferred ? ` The originals stay in ${done.from} until the copy has gone out.` : "") +
      (left.length ? ` Not copied: ${left.join("; ")}.` : "") +
      (ready ? ` ${n(ready, "change")} ${ready === 1 ? "is" : "are"} ready to send there.` : "");
  return (
    <div role={dto.kept ? "alert" : "status"} className={dto.kept ? "err cm-done" : "cm-done"}>
      <span>{text}</span>
      <button type="button" className="link-btn" onClick={() => showVault(done.to)}>
        Open {name}
      </button>
      <IconButton icon="close" label="Dismiss" onClick={onDismiss} />
    </div>
  );
}
