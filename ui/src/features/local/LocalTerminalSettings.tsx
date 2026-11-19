import { useEffect, useRef, useState } from "react";
import { setSetting, useSettings } from "../../state/tabs";
import { useUi } from "../../state/ui";
import { IS_WINDOWS } from "../../app/platform";
import { useLocalInfo } from "./local";
import { LOCAL_DEFAULTS, argsError, pathError, splitArgs, type LocalSettings } from "./localSettings";

const save = (patch: Partial<LocalSettings>) => setSetting({ local: { ...useSettings.getState().local, ...patch } });

/**
 * Settings › General › Local terminal: the shell "This device" starts, its arguments and its start folder. Each field
 * saves once it is valid and shows its error inline until then; the backend checks them again when a shell starts.
 */
export function LocalTerminalSettings() {
  const saved = useSettings((s) => s.local);
  const info = useLocalInfo((s) => s.info);
  const [shell, setShell] = useState(saved.shell);
  const [args, setArgs] = useState(saved.args.join(" "));
  const [cwd, setCwd] = useState(saved.cwd);
  const section = useRef<HTMLDivElement>(null);
  // "Local terminal settings…" on the This device row asks for this section.
  const wanted = useUi((s) => s.settingsFocus === "local");
  useEffect(() => {
    if (!wanted) return;
    section.current?.scrollIntoView?.({ block: "start" });
    document.getElementById("set-local-shell")?.focus();
    useUi.setState({ settingsFocus: null });
  }, [wanted]);
  const shellErr = pathError(shell.trim(), "shell");
  const argsErr = argsError(splitArgs(args));
  const cwdErr = pathError(cwd.trim(), "folder");
  return (
    <div ref={section} id="set-local">
      <h3>Local terminal</h3>
      <Field
        id="set-local-shell"
        label="Shell"
        note="What This device starts. Empty uses the detected default."
        value={shell}
        placeholder={info?.shell}
        error={shellErr}
        onChange={(v) => {
          setShell(v);
          if (!pathError(v.trim(), "shell")) save({ shell: v.trim() });
        }}
      />
      <Field
        id="set-local-args"
        label="Arguments"
        note={
          IS_WINDOWS
            ? "Separated by spaces."
            : "Separated by spaces. Empty starts a login shell (-l); anything here replaces that."
        }
        value={args}
        placeholder={IS_WINDOWS ? undefined : "-l"}
        error={argsErr}
        onChange={(v) => {
          setArgs(v);
          const list = splitArgs(v);
          if (!argsError(list)) save({ args: list });
        }}
      />
      <Field
        id="set-local-cwd"
        label="Start folder"
        note="Where new shells start. Empty, or a folder that is gone, uses your home folder."
        value={cwd}
        placeholder={info?.home}
        error={cwdErr}
        onChange={(v) => {
          setCwd(v);
          if (!pathError(v.trim(), "folder")) save({ cwd: v.trim() });
        }}
      />
      <div className="set-row">
        <span className="set-note">Changes apply to the next shell you open.</span>
        <button
          type="button"
          className="btn btn-sm"
          onClick={() => {
            setShell("");
            setArgs("");
            setCwd("");
            setSetting({ local: LOCAL_DEFAULTS });
          }}
        >
          Use defaults
        </button>
      </div>
    </div>
  );
}

function Field(p: {
  id: string;
  label: string;
  note: string;
  value: string;
  placeholder?: string;
  error: string | null;
  onChange: (v: string) => void;
}) {
  return (
    <div className="set-row set-row-top">
      <div className="set-text">
        <label className="set-label" htmlFor={p.id}>
          {p.label}
        </label>
        <span className="set-note" id={`${p.id}-note`}>
          {p.note}
        </span>
      </div>
      <div className="set-field">
        <input
          id={p.id}
          className="set-input"
          value={p.value}
          placeholder={p.placeholder}
          spellCheck={false}
          autoComplete="off"
          aria-invalid={p.error ? true : undefined}
          aria-describedby={p.error ? `${p.id}-note ${p.id}-err` : `${p.id}-note`}
          onChange={(e) => p.onChange(e.target.value)}
        />
        {p.error && (
          <span id={`${p.id}-err`} className="set-err" role="alert">
            {p.error}
          </span>
        )}
      </div>
    </div>
  );
}
