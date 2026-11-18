import * as Dialog from "@radix-ui/react-dialog";
import { useState, type ReactNode } from "react";
import { commands, type FolderSettingsForm, type TerminalForm } from "../../bindings";
import { useHosts } from "../../state/hosts";
import "../prompts/prompts.css";
import "./hosts.css";

/** Radix dialog shell shared by the editors. */
export function Modal({ title, onClose, wide, children }: { title: string; onClose: () => void; wide?: boolean; children: ReactNode }) {
  return (
    <Dialog.Root open onOpenChange={(o) => !o && onClose()}>
      <Dialog.Portal>
        <Dialog.Overlay className="dlg-overlay" />
        <Dialog.Content className={wide ? "dlg dlg-wide" : "dlg"} aria-describedby={undefined}>
          <Dialog.Title>{title}</Dialog.Title>
          {children}
        </Dialog.Content>
      </Dialog.Portal>
    </Dialog.Root>
  );
}

/** Destructive confirmation; never `window.confirm`. */
export function Confirm({ title, body, action, onConfirm, onClose }: { title: string; body: string; action: string; onConfirm: () => Promise<string | null>; onClose: () => void }) {
  const [err, setErr] = useState<string | null>(null);
  return (
    <Modal title={title} onClose={onClose}>
      <p>{body}</p>
      {err && <p role="alert" className="err">{err}</p>}
      <div className="dlg-actions">
        <button className="btn" onClick={onClose}>Cancel</button>
        <button className="btn btn-danger" onClick={async () => { const e = await onConfirm(); e ? setErr(e) : onClose(); }}>{action}</button>
      </div>
    </Modal>
  );
}

export type Level = { path: string[]; s: FolderSettingsForm };
export type Inherited<T> = { value: T; from: string } | null;

/** Folder settings from the root down to `folder`, root first (mirrors core `Vault::chain`). */
export const loadChain = (folder: string[]): Promise<Level[]> =>
  Promise.all(folder.concat("").map((_, n) => folder.slice(0, n)).map(async (path) => ({ path, s: await commands.getFolderSettings(path) })));

export const levelName = (path: string[]) => path[path.length - 1] ?? useHosts.getState().vault?.name ?? "vault root";

/** Nearest folder that sets `key`, as core resolves identity, jump, startup snippet and terminal. */
export function nearest<K extends "identity" | "jump" | "terminal" | "startup_snippet">(chain: Level[], key: K): Inherited<NonNullable<FolderSettingsForm[K]>> {
  for (const l of [...chain].reverse()) { const v = l.s[key]; if (v != null) return { value: v as NonNullable<FolderSettingsForm[K]>, from: levelName(l.path) }; }
  return null;
}

/** Like core `jump_of`: a host inside its own inherited jump list only hops through the entries before it. */
export function inheritedJump(chain: Level[], hostId: string | null): Inherited<string[]> {
  const j = nearest(chain, "jump");
  const at = j && hostId ? j.value.indexOf(hostId) : -1;
  return j && at >= 0 ? { ...j, value: j.value.slice(0, at) } : j;
}

/** Env merges per key, root first; returns each key's value and the folder it came from. */
export function mergedEnv(chain: Level[]): Record<string, { value: string; from: string }> {
  const out: Record<string, { value: string; from: string }> = {};
  for (const l of chain) for (const [k, v] of Object.entries(l.s.env ?? {})) out[k] = { value: v, from: levelName(l.path) };
  return out;
}

export const identityName = (id: string | null | undefined) => {
  if (!id) return "None";
  const i = useHosts.getState().identities.find((x) => x.id === id);
  return i ? `${i.label} (${i.auth_type.replace("_", "-")})` : "Unknown identity";
};
export const hostName = (id: string) => useHosts.getState().hosts.find((h) => h.id === id)?.label ?? "Unknown host";
export const jumpText = (ids: string[]) => (ids.length ? ids.map(hostName).join(" › ") : "Direct");
export const envText = (e: Record<string, string>) => Object.entries(e).map(([k, v]) => `${k}=${v}`).join(" · ") || "None";
export const parseEnv = (t: string) => Object.fromEntries(t.split("\n").map((l) => l.trim()).filter((l) => l.includes("=")).map((l) => [l.slice(0, l.indexOf("=")).trim(), l.slice(l.indexOf("=") + 1)]));

/**
 * One inheritable setting: its value, where it comes from, and Override / Reset to inherited.
 * `own` is true when this level sets the value; `editor` renders it when set here.
 */
export function InheritRow({ label, own, inherited, shown, editor, onOverride, onReset }: {
  label: string; own: boolean; inherited: Inherited<string>; shown: string; editor: ReactNode; onOverride: () => void; onReset: () => void;
}) {
  const source = own
    ? inherited ? `Set here · overrides ${inherited.from}: ${inherited.value}` : "Set here"
    : inherited ? `From ${inherited.from}` : "Not set";
  return (
    <div role="group" aria-label={label} className="irow" data-own={own}>
      <span className="irow-dot" aria-hidden="true" />
      <span className="irow-label">{label}</span>
      <div className="irow-value">
        {own ? editor : <span className="mono dim">{inherited?.value ?? shown}</span>}
        <span className="irow-src">{source}</span>
      </div>
      {own
        ? <button type="button" className="btn btn-sm btn-reset" aria-label={`Reset ${label} to inherited`} onClick={onReset}>Reset to inherited</button>
        : <button type="button" className="btn btn-sm" aria-label={`Override ${label}`} onClick={onOverride}>Override</button>}
    </div>
  );
}

export function IdentitySelect({ value, onChange, label }: { value: string | null; onChange: (v: string | null) => void; label: string }) {
  const identities = useHosts((s) => s.identities);
  return (
    <select aria-label={label} value={value ?? ""} onChange={(e) => onChange(e.target.value || null)}>
      <option value="">None</option>
      {identities.map((i) => <option key={i.id} value={i.id}>{i.label} ({i.username})</option>)}
    </select>
  );
}

/** Ordered jump hosts: chips with remove, plus a select to append. */
export function JumpPicker({ value, onChange, exclude }: { value: string[]; onChange: (v: string[]) => void; exclude?: string | null }) {
  const hosts = useHosts((s) => s.hosts);
  return (
    <div className="jump">
      {value.length === 0 && <span className="dim">Direct</span>}
      {value.map((id, i) => (
        <span key={id + i} className="chip">{hostName(id)}
          <button type="button" className="chip-x" aria-label={`Remove ${hostName(id)} from route`} onClick={() => onChange(value.filter((_, j) => j !== i))}>×</button>
        </span>
      ))}
      <select aria-label="Add jump host" value="" onChange={(e) => e.target.value && onChange([...value, e.target.value])}>
        <option value="">Add hop…</option>
        {hosts.filter((h) => h.id !== exclude && !value.includes(h.id)).map((h) => <option key={h.id} value={h.id}>{h.label}</option>)}
      </select>
    </div>
  );
}

/** Terminal prefs override the inherited ones as a whole (core: nearest wins, no field merge). */
export const TERM_FIELDS = [["font_family", "Font"], ["font_size", "Size"], ["theme", "Theme"], ["term", "TERM"], ["encoding", "Encoding"]] as const;
export const termText = (t: Record<string, unknown> | null | undefined) =>
  t ? TERM_FIELDS.filter(([k]) => t[k] != null).map(([k, l]) => `${l} ${t[k]}`).join(" · ") || "Defaults" : "Defaults";

export const EMPTY_TERM: TerminalForm = { theme: null, font_family: null, font_size: null, encoding: null, term: null };
export function TerminalEditor({ value, onChange }: { value: TerminalForm; onChange: (t: TerminalForm) => void }) {
  return (
    <div className="term-ed">
      {TERM_FIELDS.map(([k, l]) => (
        <label key={k}>{l}
          <input type={k === "font_size" ? "number" : "text"} value={value[k] ?? ""}
            onChange={(e) => onChange({ ...value, [k]: e.target.value === "" ? null : k === "font_size" ? Number(e.target.value) : e.target.value })} />
        </label>
      ))}
    </div>
  );
}

/** Native open-file dialog (granted by `dialog:allow-open`); null when cancelled. */
export async function pickFile(title: string): Promise<string | null> {
  const { open } = await import("@tauri-apps/plugin-dialog");
  const r = await open({ title, multiple: false, directory: false });
  return typeof r === "string" ? r : null;
}
