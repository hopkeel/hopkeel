import { useId, useRef, useState } from "react";
import { commands, type TunnelKindDto } from "../../bindings";
import { Icon } from "../../app/icons";
import { SavedIn } from "../hosts/common";
import { errText, useCreateTarget, useHosts } from "../../state/hosts";
import { toast, toastFailed } from "../../app/toast";
import { BUSY, SaveButton, useSave } from "../../app/useSave";
import { parseHostPort, type HostPort } from "./hostPort";
import { KIND_LABEL, isLoopback, startTunnel, useTunnels } from "./store";
import { rovingTo } from "../../app/Segmented";

/** Whose tunnels: a saved host's, or a folder's (inherited by every host below). */
export type Owner = { hostId: string; hostLabel: string } | { folder: string[] };

const KINDS: readonly { kind: TunnelKindDto; text: string }[] = [
  { kind: "local", text: "Local — reach a remote port here" },
  { kind: "remote", text: "Remote — expose a local port there" },
  { kind: "dynamic", text: "SOCKS proxy" },
];

/** A listen port for an untouched field: SOCKS 1080, Remote 8080, Local 1 + the target port (15432 for 5432), else
 * 8080; one up while another saved tunnel listens there. */
function suggestPort(kind: TunnelKindDto, target: HostPort, used: readonly number[]): number {
  let p = kind === "dynamic" ? 1080 : kind === "local" && target.ok ? target.port + 10000 : 8080;
  if (p > 65535 && target.ok) p = target.port;
  while (used.includes(p) && p < 65535) p++;
  return p;
}

/** Board M2TunnelFields' "New tunnel" panel. A host's tunnel is saved and started; a folder's is only saved. */
export function TunnelForm(p: Owner & { onDone: () => void }) {
  const host = "hostId" in p ? p : null;
  const where = host ? host.hostLabel : "the host";
  const used = useTunnels((s) => s.rows.map((r) => r.bind_port).join(","));
  const [kind, setKind] = useState<TunnelKindDto>("local");
  // null: untouched, so it shows (and saves) the suggestion.
  const [listenText, setListen] = useState<string | null>(null);
  const [forwardText, setForward] = useState("");
  const [touched, setTouched] = useState<ReadonlySet<string>>(new Set());
  const [tried, setTried] = useState(false);
  const [auto, setAuto] = useState(false);
  const [err, setErr] = useState<string | null>(null);
  const { saving, run } = useSave();
  // Saved once: the start that follows (an SSH connect, maybe a confirm) must not let a second click save another.
  const done = useRef(false);
  const [started, setStarted] = useState(false);
  // Taken when the form opened: a vault switch meanwhile never moves the save (owner R1 review F1).
  const create = useCreateTarget();
  // A host's tunnel lives in the host's own vault, so it never references a host across vaults.
  const hostVault = useHosts((s) => (host ? s.hosts.find((x) => x.id === host.hostId)?.vault_id : undefined));
  const createIn = hostVault ?? create.id;
  const block = hostVault ? null : create.block;
  const dynamic = kind === "dynamic";
  const remote = kind === "remote";
  const forward = parseHostPort(forwardText, 1);
  const listenValue = listenText ?? `127.0.0.1:${suggestPort(kind, forward, used.split(",").map(Number))}`;
  const listen = parseHostPort(listenValue, 0);
  const shows = (f: string) => tried || touched.has(f);
  const touch = (f: string) => setTouched(new Set([...touched, f]));
  const listenSide = remote ? where : "this computer";
  const who = !listen.ok
    ? null
    : isLoopback(listen.host)
      ? `Only ${listenSide} can connect`
      : `Anyone who can reach ${listenSide} can connect`;

  async function save() {
    if (done.current) return;
    setTried(true);
    if (!listen.ok || (!dynamic && !forward.ok)) return;
    const vaultId = hostVault ?? create.id;
    if (!vaultId) return setErr("Choose a vault");
    const name = `${KIND_LABEL[kind]} ${listen.port}`;
    let saved = false;
    try {
      const id = await run(() =>
        commands.saveTunnel({
          id: null,
          // The vault the user is in (the Hosts nav's section), never a silent default.
          vault_id: vaultId,
          label: name,
          kind,
          bind_addr: listen.host,
          bind_port: listen.port,
          target_host: forward.ok && !dynamic ? forward.host : null,
          target_port: forward.ok && !dynamic ? forward.port : null,
          auto_start: auto,
          host_id: host?.hostId ?? null,
          folder: "folder" in p ? p.folder : null,
        }),
      );
      if (id === BUSY) return;
      saved = true;
      done.current = true;
      setStarted(true);
      toast(`Saved ${name}`);
      await useTunnels.getState().refresh();
      const r = host && useTunnels.getState().rows.find((x) => x.id === id && x.host_id === host.hostId);
      // A listener off loopback asks first (PublicBindConfirm).
      if (r) await startTunnel(r);
      p.onDone();
    } catch (e) {
      // Saved but not started: the start's own refusal, inline only.
      setErr(saved ? errText(e) : toastFailed(`Couldn't save ${name}`, e));
    }
  }

  // Not a <form>: this sits inside the host editor's form, and Enter here must not save the host.
  return (
    <section aria-label="New tunnel" className="tun-new">
      <h4>New tunnel</h4>
      <div role="radiogroup" aria-label="Type" className="tun-kinds">
        {KINDS.map((k, i) => (
          <button
            key={k.kind}
            type="button"
            role="radio"
            aria-checked={kind === k.kind}
            // One Tab stop (A-03): the chosen type; the arrows, Home and End choose and move.
            tabIndex={kind === k.kind ? 0 : -1}
            onClick={() => setKind(k.kind)}
            onKeyDown={(e) => {
              const to = rovingTo(e.key, i, KINDS.length);
              const next = to === null ? undefined : KINDS[to];
              if (!next) return;
              e.preventDefault();
              setKind(next.kind);
              e.currentTarget.parentElement?.querySelectorAll<HTMLElement>("button")[to ?? 0]?.focus();
            }}
          >
            {k.text}
          </button>
        ))}
      </div>
      <HostPortField
        label="Listen on"
        side={listenSide}
        value={listenValue}
        set={setListen}
        onBlur={() => touch("listen")}
        error={shows("listen") && !listen.ok ? listen.error : null}
        hint={
          listen.ok && listen.port === 0
            ? "Port 0 picks a free port"
            : dynamic
              ? "No Forward to: the proxy decides per request"
              : remote
                ? "The port opens on the server"
                : "IPv6 in brackets: [::1]:8080"
        }
      />
      {!dynamic && (
        <HostPortField
          label="Forward to"
          side={`as seen from ${remote ? "this computer" : where}`}
          value={forwardText}
          set={setForward}
          onBlur={() => touch("forward")}
          error={shows("forward") && !forward.ok ? forward.error : null}
          hint={`Reached from ${remote ? "this computer" : where}`}
        />
      )}
      <div className="tun-new-foot">
        <label className="tun-check">
          <input type="checkbox" checked={auto} onChange={(e) => setAuto(e.target.checked)} />
          {host ? `Start when ${host.hostLabel} connects` : "Start when a host connects"}
        </label>
        <span className="tun-grow" />
        {who && <span className="dim tun-small">{who}</span>}
      </div>
      <div className="tun-new-acts">
        <button type="button" className="btn btn-sm" onClick={p.onDone}>
          Cancel
        </button>
        <SavedIn id={createIn} />
        {/* Always inside an editor flyover: the editor's own Save is the one primary. */}
        <SaveButton
          saving={saving}
          type="button"
          className="btn btn-sm"
          disabled={!!block || started}
          title={block ?? undefined}
          onClick={() => void save()}
        >
          {host ? "Save and start" : "Save"}
        </SaveButton>
      </div>
      {err && (
        <p role="alert" className="err">
          {err}
        </p>
      )}
    </section>
  );
}

/** One host:port field; the error, when there is one, replaces the hint. */
function HostPortField(
  p: Readonly<{
    label: string;
    side: string;
    value: string;
    set: (v: string) => void;
    onBlur: () => void;
    error: string | null;
    hint: string;
  }>,
) {
  const id = useId();
  return (
    <div className="tun-field">
      <label htmlFor={id} className="tun-lab">
        {p.label} <span className="tun-q">· {p.side}</span>
      </label>
      <input
        id={id}
        className="mono"
        placeholder="host:port"
        spellCheck={false}
        autoComplete="off"
        value={p.value}
        aria-invalid={p.error ? true : undefined}
        aria-describedby={`${id}-d`}
        onChange={(e) => p.set(e.target.value)}
        onBlur={p.onBlur}
        onKeyDown={(e) => e.key === "Enter" && e.preventDefault()}
      />
      {p.error ? (
        <span id={`${id}-d`} className="tun-err">
          <Icon name="alert" />
          {p.error}
        </span>
      ) : (
        <span id={`${id}-d`} className="tun-hint">
          {p.hint}
        </span>
      )}
    </div>
  );
}
