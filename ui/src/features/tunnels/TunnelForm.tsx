import { useState } from "react";
import { commands, type TunnelKindDto } from "../../bindings";
import { errText } from "../../state/hosts";
import { KIND_LABEL, startTunnel, useTunnels } from "./store";

/** Whose tunnels: a saved host's, or a folder's (inherited by every host below). */
export type Owner = { hostId: string; hostLabel: string } | { folder: string[] };

const KINDS: readonly { kind: TunnelKindDto; text: string }[] = [
  { kind: "local", text: "Local — reach a remote port here" },
  { kind: "remote", text: "Remote — expose a local port there" },
  { kind: "dynamic", text: "SOCKS proxy" },
];

/** A whole number from `min` to 65535, else null. */
export function parsePort(s: string, min: 0 | 1): number | null {
  const t = s.trim();
  if (!/^\d{1,5}$/.test(t)) return null;
  const n = Number(t);
  return n >= min && n <= 65535 ? n : null;
}

/** Board 7's "New tunnel" panel. A host's tunnel is saved and started; a folder's is only saved. */
export function TunnelForm(p: Owner & { onDone: () => void }) {
  const host = "hostId" in p ? p : null;
  const where = host ? host.hostLabel : "the host";
  const [kind, setKind] = useState<TunnelKindDto>("local");
  const [bindPort, setBindPort] = useState("");
  const [targetHost, setTargetHost] = useState("");
  const [targetPort, setTargetPort] = useState("");
  const [auto, setAuto] = useState(false);
  const [err, setErr] = useState<string | null>(null);
  const dynamic = kind === "dynamic";

  async function save() {
    // Checked here so the user reads a sentence, never the backend's parse error.
    const bind_port = parsePort(bindPort, 0);
    const target_port = dynamic ? null : parsePort(targetPort, 1);
    if (bind_port === null)
      return setErr("The listen port must be a whole number from 0 to 65535 (0 picks a free one).");
    if (!dynamic && !targetHost.trim()) return setErr("Enter the target host.");
    if (!dynamic && target_port === null) return setErr("The target port must be a whole number from 1 to 65535.");
    try {
      const id = await commands.saveTunnel({
        id: null,
        label: `${KIND_LABEL[kind]} ${bind_port}`,
        kind,
        bind_addr: "127.0.0.1",
        bind_port,
        target_host: dynamic ? null : targetHost.trim(),
        target_port,
        auto_start: auto,
        host_id: host?.hostId ?? null,
        folder: "folder" in p ? p.folder : null,
      });
      await useTunnels.getState().refresh();
      const r = host && useTunnels.getState().rows.find((x) => x.id === id && x.host_id === host.hostId);
      if (r) await startTunnel(r);
      p.onDone();
    } catch (e) {
      setErr(errText(e));
    }
  }

  // Not a <form>: this sits inside the host editor's form, and Enter here must not save the host.
  return (
    <section aria-label="New tunnel" className="tun-new">
      <h4>New tunnel</h4>
      <div role="radiogroup" aria-label="Type" className="tun-kinds">
        {KINDS.map((k) => (
          <button
            key={k.kind}
            type="button"
            role="radio"
            aria-checked={kind === k.kind}
            onClick={() => setKind(k.kind)}
          >
            {k.text}
          </button>
        ))}
      </div>
      <div className="tun-fields">
        <Field label={kind === "remote" ? `Port on ${where}` : "Local port"} value={bindPort} set={setBindPort} />
        {!dynamic && (
          <>
            <Field
              label={`Target host (as seen from ${kind === "remote" ? "this computer" : where})`}
              value={targetHost}
              set={setTargetHost}
              text
            />
            <Field label="Target port" value={targetPort} set={setTargetPort} />
          </>
        )}
      </div>
      <div className="tun-new-foot">
        <label className="tun-check">
          <input type="checkbox" checked={auto} onChange={(e) => setAuto(e.target.checked)} />
          {host ? `Start when ${host.hostLabel} connects` : "Start when a host connects"}
        </label>
        <span className="tun-grow" />
        <span className="dim tun-small">Listens on localhost only</span>
        <button type="button" className="btn btn-sm" onClick={p.onDone}>
          Cancel
        </button>
        {/* In a host's editor the flyover's Save is the one primary. */}
        <button type="button" className={host ? "btn btn-sm" : "btn btn-sm btn-primary"} onClick={() => void save()}>
          {host ? "Save and start" : "Save"}
        </button>
      </div>
      {err && (
        <p role="alert" className="err">
          {err}
        </p>
      )}
    </section>
  );
}

function Field({
  label,
  value,
  set,
  text,
}: {
  label: string;
  value: string;
  set: (v: string) => void;
  text?: boolean;
}) {
  return (
    <label className="tun-field">
      {label}
      <input
        className="mono"
        inputMode={text ? undefined : "numeric"}
        value={value}
        onChange={(e) => set(e.target.value)}
        onKeyDown={(e) => e.key === "Enter" && e.preventDefault()}
      />
    </label>
  );
}
