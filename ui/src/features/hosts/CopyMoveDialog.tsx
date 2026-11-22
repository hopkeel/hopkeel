import { useEffect, useId, useMemo, useState } from "react";
import { commands, type CopyToVaultDto, type CopyToVaultForm, type NotCopiedDto } from "../../bindings";
import { errText, teamIds, useHosts } from "../../state/hosts";
import { useSettings } from "../../state/tabs";
import { encryptedFor } from "../vaults/FirstSecret";
import { PERSONAL_COLOUR, vaultInk } from "../vaults/colours";
import { showVault } from "../vaults/store";
import { IconButton } from "../../app/icons";
import type { CopyMove } from "./clipboard";
import { Modal } from "./common";
import { within } from "./moves";

/** A copy or move between vaults that went through: for the result line (D1). */
export type CopyMoveDone = { mode: CopyMove["mode"]; to: string; dto: CopyToVaultDto };
type Dest = { vault: string; path: readonly string[] };

const n = (count: number, one: string, many = `${one}s`) => `${count} ${count === 1 ? one : many}`;
const keyOf = (d: Dest) => `${d.vault}:${d.path.join("/")}`;

/**
 * The outcome (D1), announced (A-05) and kept until dismissed: where they went, what was left out, and how many changes
 * wait to be sent there (live: it goes once they are sent). A move whose originals stayed says so instead, as an alert.
 */
export function CopyMoveResult({ done, onDismiss }: { done: CopyMoveDone; onDismiss: () => void }) {
  const v = useHosts((s) => s.vaults.find((x) => x.id === done.to));
  const name = v?.name ?? "the other vault";
  const ready = v?.ready_to_send ?? 0;
  const left = done.dto.not_copied.map(notCopiedText);
  const text = done.dto.kept
    ? done.dto.kept
    : `${done.mode === "move" ? "Moved" : "Copied"} ${n(done.dto.hosts, "host")} to ${name}.` +
      (left.length ? ` Not copied: ${left.join("; ")}.` : "") +
      (ready ? ` ${n(ready, "change")} ${ready === 1 ? "is" : "are"} ready to send there.` : "");
  return (
    <div role={done.dto.kept ? "alert" : "status"} className={done.dto.kept ? "err cm-done" : "cm-done"}>
      <span>{text}</span>
      <button type="button" className="link-btn" onClick={() => showVault(done.to)}>
        Open {name}
      </button>
      <IconButton icon="close" label="Dismiss" onClick={onDismiss} />
    </div>
  );
}

/** One line for a person, as core words it: "jump host bastion-eu". */
export function notCopiedText(x: NotCopiedDto): string {
  switch (x.kind) {
    case "JumpHost":
      return `jump host ${x.label}`;
    case "KnownHost":
      return x.different_key
        ? `known host ${x.host}:${x.port} (the target has a different key for it)`
        : `known host ${x.host}:${x.port} (connect once to trust its key here)`;
    case "InheritedSettings":
      return `settings inherited from folder ${x.folder.join("/")} (set them on the copy)`;
    case "AutoStart":
      return `tunnel ${x.tunnel} won't start on its own (the original does)`;
  }
}

/** Where it lands: the chosen folder, or a new folder typed under it. */
const targetOf = (d: Dest, newName: string | null) => [...d.path, ...(newName?.trim() ? [newName.trim()] : [])];
const formOf = (req: CopyMove, d: Dest, newName: string | null, also: readonly string[]): CopyToVaultForm => ({
  from: req.from,
  hosts: [...req.hosts],
  folders: req.folders.map((f) => [...f]),
  also_copy: [...also],
  to: d.vault,
  target: targetOf(d, newName),
});

/** Every folder of each vault this device can write to (personal first, then teams), from the host list. */
function useDestinations() {
  const vaults = useHosts((s) => s.vaults);
  const hosts = useHosts((s) => s.hosts);
  const teams = teamIds(vaults);
  // A read-only vault, or one still waiting to be let in, takes nothing.
  return vaults
    .filter((v) => !v.read_only && !v.joining)
    .map((v) => {
      const mine = hosts.filter((h) => (v.role === "owner" ? !teams.has(h.vault_id) : h.vault_id === v.id));
      const paths = new Set(mine.flatMap((h) => h.folder.map((_, i) => h.folder.slice(0, i + 1).join("/"))));
      return { vault: v, folders: [...paths].sort().map((p) => p.split("/")) };
    });
}

/**
 * Copy to… / Move to… between vaults (owner R3, board OwnerCopyMove): pick a destination (B), then the confirm says
 * what goes, what is copied instead and why, and who it is encrypted for (C). Nothing is written until the confirm's
 * button; a refusal (E) keeps the dialog open. `req.dest` (a Paste in another vault) opens the confirm at once. A
 * destination in the source vault itself goes back through the tab's own paste (`onSameVault`).
 */
export function CopyMoveDialog({
  req,
  onClose,
  onDone,
  onSameVault,
}: {
  req: CopyMove;
  onClose: () => void;
  onDone: (d: CopyMoveDone) => void;
  onSameVault: (mode: CopyMove["mode"], path: readonly string[]) => void;
}) {
  const dests = useDestinations();
  const hosts = useHosts((s) => s.hosts);
  const teams = teamIds(useHosts((s) => s.vaults));
  const colours = useSettings((s) => s.vaultColours);
  const [mode, setMode] = useState(req.mode);
  const [dest, setDest] = useState<Dest | null>(req.dest ?? null);
  const [newName, setNewName] = useState<string | null>(null);
  // Why each folder takes nothing from this device (check_write_into), by `keyOf`.
  const [refused, setRefused] = useState<Record<string, string>>({});
  // The preview asked for (`also`: jump hosts copied along), and what came back for it.
  const [ask, setAsk] = useState<{ also: readonly string[] | null } | null>(req.dest ? { also: null } : null);
  const [pre, setPre] = useState<{ for: typeof ask; dto?: CopyToVaultDto; err?: string } | null>(null);
  const [jumps, setJumps] = useState<readonly { id: string; label: string }[]>([]);
  const [run, setRun] = useState<{ busy: boolean; err?: string }>({ busy: false });
  const errId = useId();

  const vaultName = (id: string) => dests.find((d) => d.vault.id === id)?.vault.name ?? "the vault";
  const target = dest ? targetOf(dest, newName) : null;

  // Every destination as one string ("vault:a/b" per line): a refresh that changes nothing doesn't ask again.
  const destKeys = dests
    .flatMap((d) => [[], ...d.folders].map((path) => keyOf({ vault: d.vault.id, path })))
    .join("\n");
  useEffect(() => {
    let live = true;
    void Promise.all(
      destKeys.split("\n").map((k) => {
        const [vault = "", path = ""] = k.split(/:(.*)/s);
        return commands.checkWriteInto(vault, path ? path.split("/") : []).then(
          () => null,
          (e: unknown) => [k, errText(e)] as const,
        );
      }),
    ).then((rs) => {
      if (live) setRefused(Object.fromEntries(rs.filter((r) => r !== null)));
    });
    return () => {
      live = false;
    };
  }, [destKeys]);

  // The preview for the confirm: counts, what is copied instead and why, who reads it there. Writes nothing.
  const f = useMemo(() => (ask && dest ? formOf(req, dest, newName, ask.also ?? []) : null), [ask, dest, newName, req]);
  useEffect(() => {
    if (!ask || !f) return;
    let live = true;
    commands.copyToVault(f, mode === "move" ? "preview_move" : "preview_copy").then(
      (dto) => {
        if (!live) return;
        const js = dto.not_copied.flatMap((x) => (x.kind === "JumpHost" ? [{ id: x.id, label: x.label }] : []));
        // The first answer: every jump host outside the selection is ticked by default, and asked again with them.
        if (ask.also === null && js.length) {
          setJumps(js);
          setAsk({ also: js.map((j) => j.id) });
          return;
        }
        setPre({ for: ask, dto });
      },
      (e: unknown) => live && setPre({ for: ask, err: errText(e) }),
    );
    return () => {
      live = false;
    };
  }, [ask, f, mode]);

  const pending = !!ask && pre?.for !== ask;
  // The last preview stays on screen while the next one loads (a ticked jump host): the confirm never blinks away.
  const dto = !!ask && pre?.dto;
  const sameVault = dest?.vault === req.from;
  const nothing = mode === "move" ? "Nothing was moved." : "Nothing was copied.";
  const pickErr = !pending && pre?.err ? `${pre.err} ${nothing}` : null;
  const verb = mode === "move" ? "Move" : "Copy";

  const go = () => {
    if (!dest || !target) return;
    if (sameVault) {
      onSameVault(mode, target);
      return onClose();
    }
    setJumps([]);
    setPre(null);
    setAsk({ also: null });
  };
  const toggleJump = (id: string, on: boolean) => {
    const now = ask?.also ?? [];
    setAsk({ also: on ? [...now, id] : now.filter((x) => x !== id) });
  };
  async function commit() {
    if (!dest) return;
    const body = formOf(req, dest, newName, ask?.also ?? []);
    setRun({ busy: true });
    try {
      const out = await commands.copyToVault(body, mode);
      onDone({ mode, to: dest.vault, dto: out });
    } catch (e) {
      // Core's own words: a failed change leaves nothing, or says what it could not undo.
      setRun({ busy: false, err: errText(e) });
    }
  }

  // A Paste in another vault opens on the confirm: nothing shows until its first preview is in (or refused).
  if (req.dest && !pre && pending) return null;
  if (dto && dest && target) {
    const team = dests.some((d) => d.vault.id === dest.vault && d.vault.role !== "owner");
    const place = [vaultName(dest.vault), ...target].join(" › ");
    const v = mode;
    const kept = (kind: string) => dto.still_used.filter((x) => x.startsWith(`${kind} `)).length;
    const ids = Math.max(0, dto.identities - kept("identity"));
    const keys = Math.max(0, dto.keys - kept("key"));
    const rows: { name: string; what: string }[] = [
      { name: n(dto.hosts, "host"), what: v },
      // Those still used here are copied and listed on their own row below, with why.
      ...(ids + keys
        ? [
            {
              name: [ids && n(ids, "identity", "identities"), keys && n(keys, "key")].filter(Boolean).join(" and "),
              what: v,
            },
          ]
        : []),
      ...(dto.secrets ? [{ name: n(dto.secrets, "saved secret"), what: v }] : []),
      ...dto.still_used.map((s) => {
        const [name = s, why = ""] = s.split(/: (.*)/s);
        return { name, what: `copy: ${why.replace(/^copied, /, "")}` };
      }),
      ...dto.reused.map((r) => ({ name: r, what: "already there" })),
      ...dto.not_copied.filter((x) => x.kind !== "JumpHost").map((x) => ({ name: notCopiedText(x), what: "left out" })),
    ];
    return (
      <Modal title={`${verb} ${n(dto.hosts, "host")} to ${place}?`} onClose={onClose}>
        {run.err && (
          <p role="alert" className="err cm-refused">
            {run.err}
          </p>
        )}
        {team && dto.secrets > 0 && <p>{encryptedFor(dto.encrypted_for)}</p>}
        <ul className="cm-items" aria-label="What goes">
          {rows.map((r) => (
            <li key={r.name}>
              <span>{r.name}</span>
              <span className="dim">{r.what}</span>
            </li>
          ))}
        </ul>
        {jumps.map((j) => (
          <label key={j.id} className="cm-also">
            <input
              type="checkbox"
              checked={ask?.also?.includes(j.id) ?? false}
              onChange={(e) => toggleJump(j.id, e.currentTarget.checked)}
            />
            <span>
              Also copy {j.label}
              <span className="dim small cm-sub">
                Jump host outside the selection; left out, the copies dial directly.
              </span>
            </span>
          </label>
        ))}
        {team && dto.secrets > 0 && <p className="dim small">They wait in Ready to send until you send them.</p>}
        <div className="dlg-actions">
          <button type="button" className="btn" onClick={onClose}>
            Cancel
          </button>
          <button
            type="button"
            className="btn btn-primary"
            disabled={run.busy || pending}
            onClick={() => void commit()}
          >
            {verb}
          </button>
        </div>
      </Modal>
    );
  }

  const what =
    req.folders.length + req.hosts.length > 1
      ? n(req.folders.length + req.hosts.length, "item")
      : (req.folders[0]?.[req.folders[0].length - 1] ?? hosts.find((h) => h.id === req.hosts[0])?.label ?? "item");
  const personalSrc = dests.find((d) => d.vault.id === req.from)?.vault.role === "owner";
  const inSrc = (h: { vault_id: string }) => (personalSrc ? !teams.has(h.vault_id) : h.vault_id === req.from);
  const count = hosts.filter(
    (h) => req.hosts.includes(h.id) || (inSrc(h) && req.folders.some((g) => within(h.folder, [...g]))),
  ).length;
  const isSource = (d: Dest) => d.vault === req.from && req.folders.some((g) => within([...d.path], [...g]));
  // Inside a team vault nothing moves or pastes (as the tab): its own folders aren't destinations.
  const teamSrc = teams.has(req.from);
  const option = (d: Dest, label: string, level: number, dot?: string) => {
    const k = keyOf(d);
    const why = isSource(d) ? "Source" : teamSrc && d.vault === req.from ? "Same vault" : refused[k];
    const id = `${errId}-${k}`;
    return (
      <li key={k} className="cm-dest" data-on={dest && keyOf(dest) === k} style={{ paddingLeft: 8 + level * 16 }}>
        <label>
          <input
            type="radio"
            name="cm-dest"
            aria-label={[vaultName(d.vault), ...d.path].join(" › ")}
            aria-describedby={why ? id : undefined}
            disabled={!!why}
            checked={!!dest && keyOf(dest) === k}
            onChange={() => {
              setDest(d);
              setAsk(null);
            }}
          />
          {dot && <span className="vdot" style={vaultInk(dot)} aria-hidden="true" />}
          <span>{label}</span>
          {why && (
            <span id={id} className="dim small cm-why">
              {why}
            </span>
          )}
        </label>
      </li>
    );
  };
  return (
    <Modal title={`Copy or move ${what}`} onClose={onClose} wide>
      {pickErr && (
        <p role="alert" className="err cm-refused">
          {pickErr}
        </p>
      )}
      <p className="dim">{n(count, "host")}, with the identities, keys and host keys they use.</p>
      <div className="cm-mode" role="group" aria-label="Copy or move">
        {(["copy", "move"] as const).map((m) => (
          <button
            key={m}
            type="button"
            aria-pressed={mode === m}
            onClick={() => {
              setMode(m);
              setAsk(null);
            }}
          >
            {m === "copy" ? "Copy" : "Move"}
          </button>
        ))}
      </div>
      <fieldset className="cm-dests">
        <legend className="dim small">Destination</legend>
        <ul>
          {dests.flatMap((d) => [
            option({ vault: d.vault.id, path: [] }, d.vault.name, 0, colours[d.vault.id] ?? PERSONAL_COLOUR),
            ...d.folders.map((p) => option({ vault: d.vault.id, path: p }, p[p.length - 1] ?? "", p.length)),
          ])}
        </ul>
      </fieldset>
      <div className="cm-foot">
        {newName === null ? (
          <button type="button" className="btn btn-sm" disabled={!dest} onClick={() => setNewName("")}>
            New folder here
          </button>
        ) : (
          <input
            aria-label="New folder name"
            placeholder="Folder name"
            value={newName}
            // oxlint-disable-next-line jsx-a11y/no-autofocus -- the person just asked for the field
            autoFocus
            onChange={(e) => {
              setNewName(e.currentTarget.value);
              setAsk(null);
            }}
          />
        )}
        <span className="dim small" role="status">
          {target && dest ? (
            <>
              Lands in <strong>{[vaultName(dest.vault), ...target].join(" › ")}</strong>
            </>
          ) : (
            "Choose where it goes."
          )}
        </span>
      </div>
      <div className="dlg-actions">
        <button type="button" className="btn" onClick={onClose}>
          Cancel
        </button>
        <button type="button" className="btn btn-primary" disabled={!dest || pending} onClick={go}>
          {verb}…
        </button>
      </div>
    </Modal>
  );
}
