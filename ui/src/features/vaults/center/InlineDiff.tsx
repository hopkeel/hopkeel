import { useState } from "react";
import { commands, type ChangeDiffDto } from "../../../bindings";
import { errText } from "../../../state/hosts";
import { FileCard } from "../changes/ChangeDiff";

/** A row's View diff, opened in place under it so the person keeps their spot in the list. Sealed values come from
 * core as "Sealed value changed", never their text. */
export function useInlineDiff(vaultId: string, id: string, labels: readonly [string, string]) {
  const [diff, setDiff] = useState<ChangeDiffDto | null>(null);
  const [err, setErr] = useState<string | null>(null);
  const toggle = () => {
    setErr(null);
    if (diff) return setDiff(null);
    commands.changeDiff(vaultId, id).then(setDiff, (e: unknown) => setErr(errText(e)));
  };
  const body = (
    <>
      {err && (
        <p role="alert" className="err">
          {err}
        </p>
      )}
      {diff && (
        <div className="sc-diff">
          {diff.files.map((f) => (
            <FileCard
              key={f.path}
              f={f}
              base={diff.parents[0]?.short ?? "—"}
              incoming={diff.change.short}
              labels={labels}
            />
          ))}
        </div>
      )}
    </>
  );
  return { open: !!diff, toggle, body };
}
