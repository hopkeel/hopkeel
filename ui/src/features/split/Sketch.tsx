import { useEffect, useState, type CSSProperties } from "react";
import { useHosts } from "../../state/hosts";
import { useSessions } from "../../state/sessions";
import { useSettings } from "../../state/tabs";
import { focusedOf } from "../panes/panes";
import { OPEN_DIALOG } from "../prompts/dialog";
import { PERSONAL_COLOUR, vaultInk } from "../vaults/colours";
import { COLS, ROWS, cancelSketch, openLayout, overlaps, saveLayout, sketchShape, useSplit, type Rect } from "./split";
import "./split.css";

const span = (a: [number, number], b: [number, number]): Rect => ({
  c0: Math.min(a[0], b[0]),
  r0: Math.min(a[1], b[1]),
  c1: Math.max(a[0], b[0]) + 1,
  r1: Math.max(a[1], b[1]) + 1,
});
const area = (r: Rect): CSSProperties => ({
  gridColumn: `${r.c0 + 1} / ${r.c1 + 1}`,
  gridRow: `${r.r0 + 1} / ${r.r1 + 1}`,
});

/** A picked tab's title, vault name and vault colour (local and quick sessions are Personal's). */
function usePickLook(tab: string) {
  const title = useSessions((s) => s.sessions[focusedOf(tab) ?? tab]?.title ?? "");
  const hostId = useSessions((s) => s.sessions[focusedOf(tab) ?? tab]?.hostId ?? null);
  const vaultId = useHosts((h) => (hostId ? h.hosts.find((x) => x.id === hostId)?.vault_id : undefined) ?? h.vault?.id);
  const name = useHosts((h) => h.vaults.find((v) => v.id === vaultId)?.name ?? "Personal");
  const colour = useSettings((s) => (vaultId ? s.vaultColours[vaultId] : undefined)) ?? PERSONAL_COLOUR;
  return { title, name, colour };
}

/**
 * Sketch: the terminal area becomes a 4×3 grid. Dragging across cells makes a pane, which takes the next picked
 * session (numbered as in the tabs, tinted by vault). Open waits until every pick has a pane; cells left unused join
 * the neighbouring pane. The panels stay mounted underneath.
 */
export function Sketch() {
  const sketching = useSplit((s) => s.sketching);
  return sketching ? <SketchGrid /> : null;
}

function SketchGrid() {
  const picked = useSplit((s) => s.picked);
  const [rects, setRects] = useState<readonly Rect[]>([]);
  const [from, setFrom] = useState<[number, number] | null>(null);
  const [to, setTo] = useState<[number, number] | null>(null);
  const [naming, setNaming] = useState(false);
  const [name, setName] = useState("");
  const [saved, setSaved] = useState<string | null>(null);
  const [nameErr, setNameErr] = useState<string | null>(null);
  const draft = from && to ? span(from, to) : null;
  const full = rects.length >= picked.length;
  const shape = full ? sketchShape(rects) : null;
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key !== "Escape" || e.defaultPrevented || document.querySelector(OPEN_DIALOG)) return;
      if (e.target instanceof HTMLInputElement) return setNaming(false);
      cancelSketch();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, []);
  const end = () => {
    if (draft && !full && !rects.some((r) => overlaps(r, draft))) {
      setRects([...rects, draft]);
      setSaved(null);
    }
    setFrom(null);
    setTo(null);
  };
  const why = !full
    ? `Draw a pane for each picked session (${picked.length - rects.length} to go).`
    : shape
      ? "Numbers match the panes. Unused cells join the pane next to them."
      : "These panes can't be cut into a layout. Undo and draw again.";
  return (
    <section className="sketch" aria-label="Drawing on the screen">
      {/* oxlint-disable-next-line jsx-a11y/no-static-element-interactions -- drawing is a pointer gesture; the tray's layouts are the keyboard path */}
      <div className="sketch-grid" onPointerUp={end} onPointerLeave={end}>
        {Array.from({ length: COLS * ROWS }, (_, i) => {
          const c = i % COLS;
          const r = Math.floor(i / COLS);
          return (
            <div
              key={i}
              className="sketch-cell"
              data-cell={`${c},${r}`}
              style={area({ c0: c, r0: r, c1: c + 1, r1: r + 1 })}
              onPointerDown={(e) => {
                e.preventDefault();
                setFrom([c, r]);
                setTo([c, r]);
              }}
              onPointerEnter={() => from && setTo([c, r])}
            />
          );
        })}
        {rects.map((r, i) => (
          // Panes never overlap, so a pane's cells name it.
          <SketchPane key={`${r.c0}.${r.r0}.${r.c1}.${r.r1}`} n={i + 1} tab={picked[i] ?? ""} rect={r} />
        ))}
        {draft && !full && (
          <div
            className="sketch-draft"
            data-bad={rects.some((r) => overlaps(r, draft)) || undefined}
            style={area(draft)}
            aria-hidden="true"
          />
        )}
      </div>
      <div className="sketch-foot">
        <span className="sketch-title">Drawing on the screen</span>
        <button type="button" className="btn btn-sm" onClick={cancelSketch}>
          Cancel
        </button>
        <span className="sketch-why" role="status">
          {saved ? `Saved as ${saved}` : why}
        </span>
        <button
          type="button"
          className="btn btn-sm"
          disabled={!rects.length}
          onClick={() => {
            setRects(rects.slice(0, -1));
            setSaved(null);
          }}
        >
          Undo
        </button>
        {naming && shape ? (
          <form
            className="sketch-name"
            onSubmit={(e) => {
              e.preventDefault();
              if (!name.trim()) return;
              const taken = saveLayout(name, shape);
              if (taken) return setNameErr(taken);
              setSaved(name.trim());
              setNaming(false);
            }}
          >
            <input
              className="sketch-in"
              aria-label="Layout name"
              placeholder="Layout name"
              value={name}
              maxLength={40}
              // oxlint-disable-next-line jsx-a11y/no-autofocus -- the field was just asked for by its button
              autoFocus
              aria-invalid={!!nameErr || undefined}
              aria-describedby={nameErr ? "sketch-name-err" : undefined}
              onChange={(e) => {
                setName(e.target.value);
                setNameErr(null);
              }}
            />
            <button type="submit" className="btn btn-sm" disabled={!name.trim()}>
              Save
            </button>
            {nameErr && (
              <span id="sketch-name-err" className="sketch-err" role="alert">
                {nameErr}
              </span>
            )}
          </form>
        ) : (
          <button type="button" className="btn btn-sm" disabled={!shape} onClick={() => setNaming(true)}>
            Save as a layout
          </button>
        )}
        <button
          type="button"
          className="btn btn-sm btn-primary"
          disabled={!shape}
          onClick={() => shape && openLayout(shape)}
        >
          Open {picked.length} panes
        </button>
      </div>
    </section>
  );
}

function SketchPane({ n, tab, rect }: { n: number; tab: string; rect: Rect }) {
  const look = usePickLook(tab);
  return (
    <div className="sketch-pane" style={{ ...area(rect), ...vaultInk(look.colour) }}>
      <span className="sketch-num">{n}</span>
      <span className="sketch-host">{look.title}</span>
      <span className="sketch-vault">{look.name}</span>
    </div>
  );
}
