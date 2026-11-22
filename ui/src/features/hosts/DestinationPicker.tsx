import { useEffect, useId, useState } from "react";
import { commands, type DestinationDto } from "../../bindings";
import { errText, teamIds, useHosts } from "../../state/hosts";
import { useSettings } from "../../state/tabs";
import { PERSONAL_COLOUR, vaultInk } from "../vaults/colours";
import type { CopyMove } from "./clipboard";
import type { ExtraFolder } from "./FolderTree";
import { within } from "./moves";
import type { Dest } from "./useCopyPreview";

const keyOf = (d: Dest) => `${d.vault}:${d.path.join("/")}`;

/**
 * Every folder of each vault this device can write to (personal first, then teams; read-only and still-joining vaults
 * take nothing), with why a folder takes nothing from this device: one `copy_destinations` call per vault per open
 * (review F8). It lists folders without hosts too, and `extra` (folders that exist only in the Hosts tab).
 */
function useDestinations(extra: readonly ExtraFolder[]) {
  const vaults = useHosts((s) => s.vaults);
  const open = vaults.filter((v) => !v.read_only && !v.joining);
  const [found, setFound] = useState<Record<string, readonly DestinationDto[] | string>>({});
  // By value: a refresh that changes nothing doesn't ask again.
  const asked = JSON.stringify(
    open.map((v) => [v.id, extra.filter((x) => (x.vault ?? null) === (v.role === "owner" ? null : v.id))]),
  );
  useEffect(() => {
    let live = true;
    // why: `asked` is the JSON just built above from these very shapes.
    const wanted = JSON.parse(asked) as [string, ExtraFolder[]][];
    void Promise.all(
      wanted.map(([id, xs]) =>
        commands
          .copyDestinations(
            id,
            xs.map((x) => x.path),
          )
          .then(
            (ds) => [id, ds] as const,
            (e: unknown) => [id, errText(e)] as const,
          ),
      ),
    ).then((rs) => {
      if (live) setFound(Object.fromEntries(rs));
    });
    return () => {
      live = false;
    };
  }, [asked]);
  return open.map((v) => ({ vault: v, dests: found[v.id] }));
}

/**
 * B: Copy or Move, and where. Radios by vault (Tab reaches the group, the arrow keys move inside), each named
 * "Vault › path"; a folder this device can't write to, the source and what is under it are greyed with the reason as
 * visible text tied to the radio. "New folder here" lands it in a new folder under the chosen one.
 */
export function DestinationPicker({
  req,
  extra,
  mode,
  dest,
  newName,
  onMode,
  onDest,
  onNewName,
}: {
  req: CopyMove;
  extra: readonly ExtraFolder[];
  mode: CopyMove["mode"];
  dest: Dest | null;
  newName: string | null;
  onMode: (m: CopyMove["mode"]) => void;
  onDest: (d: Dest) => void;
  onNewName: (name: string) => void;
}) {
  const vaults = useDestinations(extra);
  const colours = useSettings((s) => s.vaultColours);
  const teams = teamIds(useHosts((s) => s.vaults));
  const ids = useId();
  const name = (id: string) => vaults.find((v) => v.vault.id === id)?.vault.name ?? "the vault";
  const isSource = (d: Dest) => d.vault === req.from && req.folders.some((g) => within([...d.path], [...g]));
  const option = (d: Dest, label: string, refused: string | null, dot?: string) => {
    const k = keyOf(d);
    // Inside a team vault nothing moves or pastes (as the tab): its own folders aren't destinations.
    const why = isSource(d) ? "Source" : teams.has(req.from) && d.vault === req.from ? "Same vault" : refused;
    const on = !!dest && keyOf(dest) === k;
    return (
      <li key={k} className="cm-dest" data-on={on} style={{ paddingLeft: 8 + d.path.length * 16 }}>
        <label>
          <input
            type="radio"
            name="cm-dest"
            aria-label={[name(d.vault), ...d.path].join(" › ")}
            aria-describedby={why ? `${ids}-${k}` : undefined}
            disabled={!!why}
            checked={on}
            onChange={() => onDest(d)}
          />
          {dot && <span className="vdot" style={vaultInk(dot)} aria-hidden="true" />}
          <span>{label}</span>
          {why && (
            <span id={`${ids}-${k}`} className="dim small cm-why">
              {why}
            </span>
          )}
        </label>
      </li>
    );
  };
  return (
    <>
      <div className="cm-mode" role="group" aria-label="Copy or move">
        {(["copy", "move"] as const).map((m) => (
          <button key={m} type="button" aria-pressed={mode === m} onClick={() => onMode(m)}>
            {m === "copy" ? "Copy" : "Move"}
          </button>
        ))}
      </div>
      <fieldset className="cm-dests">
        <legend className="dim small">Destination</legend>
        <ul>
          {vaults.flatMap(({ vault: v, dests }) =>
            typeof dests === "string"
              ? [option({ vault: v.id, path: [] }, v.name, dests, colours[v.id] ?? PERSONAL_COLOUR)]
              : (dests ?? [{ path: [], refused: null }]).map((d) =>
                  d.path.length
                    ? option({ vault: v.id, path: d.path }, d.path[d.path.length - 1] ?? "", d.refused)
                    : option({ vault: v.id, path: [] }, v.name, d.refused, colours[v.id] ?? PERSONAL_COLOUR),
                ),
          )}
        </ul>
      </fieldset>
      <div className="cm-foot">
        {newName === null ? (
          <button type="button" className="btn btn-sm" disabled={!dest} onClick={() => onNewName("")}>
            New folder here
          </button>
        ) : (
          <input
            aria-label="New folder name"
            placeholder="Folder name"
            value={newName}
            // oxlint-disable-next-line jsx-a11y/no-autofocus -- the person just asked for the field
            autoFocus
            onChange={(e) => onNewName(e.currentTarget.value)}
          />
        )}
        <span className="dim small" role="status">
          {dest ? (
            <>
              Lands in{" "}
              <strong>
                {[name(dest.vault), ...dest.path, ...(newName?.trim() ? [newName.trim()] : [])].join(" › ")}
              </strong>
            </>
          ) : (
            "Choose where it goes."
          )}
        </span>
      </div>
    </>
  );
}
