import { useEffect, useState } from "react";
import { useSnippets } from "../../state/snippets";
import { Modal } from "../hosts/common";
import { startRun, useRuns, visible } from "./runs";
import { fillTemplate, parseTemplate } from "./template";
import "./run.css";

/** Matches the backend's limit on a run's command. */
const COMMAND_MAX = 64 * 1024;
const TYPED = "";

/** Mounted once in the shell: the run dialog for the hosts it was opened for. */
export function RunDialogHost() {
  const hostIds = useRuns((s) => s.dialog);
  return hostIds ? <RunDialog key={hostIds.join()} hostIds={hostIds} /> : null;
}

/** Pick a snippet or type a command, fill its variables once for every host, see exactly what runs, then confirm. */
function RunDialog({ hostIds }: { hostIds: readonly string[] }) {
  const snippets = useSnippets((s) => s.snippets);
  const refresh = useSnippets((s) => s.refresh);
  useEffect(() => void refresh(), [refresh]);
  const [snippetId, setSnippetId] = useState(TYPED);
  const [typed, setTyped] = useState("");
  const [values, setValues] = useState<Record<string, string>>({});
  const snippet = snippets.find((s) => s.id === snippetId);
  const body = snippet ? snippet.body : typed;
  const { vars } = parseTemplate(body);
  const command = fillTemplate(body, values);
  const size = new TextEncoder().encode(command).length;
  const problem =
    command.trim() === ""
      ? "Nothing to run yet"
      : size > COMMAND_MAX
        ? "The command is over 64 KiB"
        : command.includes("\0")
          ? "The command contains a NUL character"
          : null;
  const n = hostIds.length;
  const close = () => useRuns.setState({ dialog: null });
  return (
    <Modal title={`Run on ${n} ${n === 1 ? "host" : "hosts"}`} onClose={close} wide>
      <form
        className="editor"
        onSubmit={(e) => {
          e.preventDefault();
          if (problem) return;
          close();
          void startRun(hostIds, command);
        }}
      >
        <label>
          Snippet
          <select value={snippetId} onChange={(e) => setSnippetId(e.target.value)}>
            <option value={TYPED}>Type a command</option>
            {snippets.map((s) => (
              <option key={s.id} value={s.id}>
                {s.label}
              </option>
            ))}
          </select>
        </label>
        {!snippet && (
          <label>
            Command
            <textarea className="mono" rows={3} value={typed} onChange={(e) => setTyped(e.target.value)} />
          </label>
        )}
        {vars.map((v) => (
          <label key={v.name}>
            {v.name}
            <input
              value={values[v.name] ?? v.def ?? ""}
              onChange={(e) => setValues({ ...values, [v.name]: e.target.value })}
            />
          </label>
        ))}
        <div>
          <div className="dim small">Runs as typed on each host, outside any terminal:</div>
          <pre className="run-preview mono" aria-label="Command to run">
            {command ? visible(command) : " "}
          </pre>
        </div>
        <p className="dim small">
          At most 4 hosts at once; each has 60 s and keeps up to 1 MiB of output. Results open in the Run tab.
        </p>
        {problem && command !== "" && <p className="err small">{problem}</p>}
        <div className="dlg-actions">
          <button type="button" className="btn" onClick={close}>
            Cancel
          </button>
          <button type="submit" className="btn btn-primary" disabled={problem !== null}>
            Run on {n} {n === 1 ? "host" : "hosts"}
          </button>
        </div>
      </form>
    </Modal>
  );
}
