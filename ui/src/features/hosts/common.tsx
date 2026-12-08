import { Dialog } from "@base-ui/react/dialog";
import { useEffect, useId, useRef, useState, type ReactNode } from "react";
import { commands, type FolderSettingsForm, type KeyType, type TerminalForm } from "../../bindings";
import { personalVaultId, useHosts, useSameVault } from "../../state/hosts";
import { useSettings } from "../../state/tabs";
import { setFlyoverWidth, showEditor, useUi } from "../../state/ui";
import { IconButton } from "../../app/icons";
import { Separator } from "../sidepane/Separator";
import { THEMES, THEME_IDS, isThemeId } from "../terminal/themes";
import { DIALOG_MODAL, OPEN_DIALOG } from "../prompts/dialog";
import type { InheritedVar } from "./env/EnvSection";
import "../prompts/prompts.css";
import "../sidepane/sidepane.css";
import "./hosts.css";
import { Callout } from "../../app/Callout";

/** Base UI dialog shell shared by the editors. */
export function Modal({
  title,
  onClose,
  wide,
  finalFocus,
  children,
}: {
  title: string;
  onClose: () => void;
  wide?: boolean;
  /** Where focus goes on close, when the element that opened it may be gone (Base UI's default). */
  finalFocus?: () => HTMLElement | boolean;
  children: ReactNode;
}) {
  return (
    <Dialog.Root
      open
      modal={DIALOG_MODAL}
      onOpenChange={(o, d) => {
        // A press on a toast (its ×) is not a press outside: a failed save's dialog stays open with what was typed.
        if (!o && !(d?.event?.target instanceof Element && d.event.target.closest(".toasts"))) onClose();
      }}
    >
      <Dialog.Portal>
        <Dialog.Backdrop className="dlg-overlay" />
        <Dialog.Popup className={wide ? "dlg dlg-wide" : "dlg"} finalFocus={finalFocus}>
          <Dialog.Title>{title}</Dialog.Title>
          {children}
        </Dialog.Popup>
      </Dialog.Portal>
    </Dialog.Root>
  );
}

const FLY_MIN = 380;
const FLY_STEP = 16;
/** Width bounds for a window `winW` wide: 380 to 60%, and at a narrow window 60% is both. */
const flyBounds = (winW: number) => {
  const max = Math.round(winW * 0.6);
  return { min: Math.min(FLY_MIN, max), max };
};
const clampTo = (b: { min: number; max: number }, w: number) => Math.min(b.max, Math.max(b.min, w));
/** A control focus can go back to: still in the page, outside the flyover, and not in a hidden tab panel (B-M2). */
const reachable = (x: HTMLElement | null | undefined): x is HTMLElement =>
  !!x?.isConnected && !x.closest(".flyover") && !x.closest("[hidden]");
/** Where focus goes when the flyover closes: who asked for it, else who had focus when it mounted, else the tab. */
const focusBack = (mounted: HTMLElement | null) =>
  [useUi.getState().editorInvoker, mounted].find(reachable) ??
  document.getElementById(`tab-${useUi.getState().active}`);

/** Keeps Tab inside the element handling the key: from the last focusable to the first, and back. */
function wrapTab(e: globalThis.KeyboardEvent, box: HTMLElement) {
  if (e.key !== "Tab") return;
  const all = [
    ...box.querySelectorAll<HTMLElement>(
      'button:not([disabled]), input:not([disabled]), select:not([disabled]), textarea:not([disabled]), summary, [tabindex="0"]',
    ),
  ].filter((el) => !el.closest("[hidden]"));
  const first = all[0];
  const last = all[all.length - 1];
  if (!first || !last) return;
  const at = document.activeElement;
  if (e.shiftKey && (at === first || at === box)) {
    e.preventDefault();
    last.focus();
  } else if (!e.shiftKey && at === last) {
    e.preventDefault();
    first.focus();
  }
}

/**
 * The editors' side flyover: docked right below the title bar, non-modal (no backdrop, no focus trap), so the list,
 * terminals and other tabs stay usable for copying. A plain region, not Base UI's Dialog: it sits in the layout so
 * the content narrows, and it must never match OPEN_DIALOG, which would make the page inert. Esc closes it only
 * with focus inside; F6 moves focus between it and the main area (not from a terminal: htop and mc use F6).
 */
export function Flyover({
  title,
  subtitle,
  onClose,
  footer,
  trap,
  children,
}: {
  title: string;
  /** Tab and Shift+Tab stay inside (Resolve conflict: nothing else syncs until it is answered). */
  trap?: boolean;
  /** Dim text after the title (the boards' path line: "clone from a URL"). */
  subtitle?: string;
  onClose: () => void;
  footer?: ReactNode;
  children: ReactNode;
}) {
  const titleId = useId();
  const box = useRef<HTMLElement>(null);
  const gone = useUi((s) => s.editorGone);
  const [winW, setWinW] = useState(window.innerWidth);
  useEffect(() => {
    const onResize = () => setWinW(window.innerWidth);
    window.addEventListener("resize", onResize);
    return () => window.removeEventListener("resize", onResize);
  }, []);
  const bounds = flyBounds(winW);
  const clampFly = (w: number) => clampTo(bounds, w);
  const width = clampFly(useUi((s) => s.flyoverWidth));
  const dragFrom = useRef(width);
  // Latest onClose for the native Esc listener, which is bound once.
  const close = useRef(onClose);
  const trapped = useRef(trap);
  useEffect(() => {
    close.current = onClose;
    trapped.current = trap;
  });

  // Focus moves in on open and back to the invoking control on close; F6 swaps with the last place outside.
  useEffect(() => {
    const invoker = document.activeElement instanceof HTMLElement ? document.activeElement : null;
    let outside = invoker;
    box.current?.focus();
    const onFocus = (e: FocusEvent) => {
      if (e.target instanceof HTMLElement && !box.current?.contains(e.target)) outside = e.target;
    };
    const onKey = (e: globalThis.KeyboardEvent) => {
      if (e.key !== "F6" || e.ctrlKey || e.altKey || e.metaKey || e.shiftKey) return;
      if (e.target instanceof Element && e.target.closest(".xterm")) return;
      // A trapping flyover keeps focus until it is answered or closed.
      if (trapped.current && box.current?.contains(document.activeElement)) {
        e.preventDefault();
        return;
      }
      // A modal (the discard prompt, a confirm) keeps focus until it closes (B-M1).
      if (document.querySelector(OPEN_DIALOG)) return;
      e.preventDefault();
      if (box.current?.contains(document.activeElement)) {
        const back = reachable(outside)
          ? outside
          : document.querySelector<HTMLElement>('[role="tab"][aria-selected="true"]');
        back?.focus();
      } else box.current?.focus();
    };
    // Native, on the region itself: dialogs raised from inside (portaled elsewhere in the DOM) keep their own Esc.
    const onEsc = (e: globalThis.KeyboardEvent) => {
      if (e.key !== "Escape" || e.defaultPrevented) return;
      e.preventDefault();
      close.current();
    };
    const el = box.current;
    const onTab = (e: globalThis.KeyboardEvent) => trapped.current && el && wrapTab(e, el);
    el?.addEventListener("keydown", onEsc);
    el?.addEventListener("keydown", onTab);
    window.addEventListener("focusin", onFocus);
    window.addEventListener("keydown", onKey);
    return () => {
      el?.removeEventListener("keydown", onEsc);
      el?.removeEventListener("keydown", onTab);
      window.removeEventListener("focusin", onFocus);
      window.removeEventListener("keydown", onKey);
      focusBack(invoker)?.focus();
    };
  }, []);

  return (
    <section
      ref={box}
      role="dialog"
      aria-modal="false"
      aria-labelledby={titleId}
      className="flyover"
      style={{ width }}
      tabIndex={-1}
    >
      <Separator
        orientation="vertical"
        label="Resize editor"
        now={width}
        min={bounds.min}
        max={bounds.max}
        onStep={(dir) => setFlyoverWidth(clampFly(width - dir * FLY_STEP))}
        onDragStart={() => (dragFrom.current = width)}
        onDrag={(d) => setFlyoverWidth(clampFly(dragFrom.current - d))}
      />
      <header className="flyover-head">
        <h2 id={titleId}>{title}</h2>
        {subtitle && <span className="flyover-sub dim small">{subtitle}</span>}
        <IconButton icon="close" label="Close editor" onClick={onClose} />
      </header>
      <div className="flyover-body">
        {gone && (
          <Callout tone="warn" role="alert">
            {gone}. Your changes can't be saved.
          </Callout>
        )}
        {children}
      </div>
      {gone ? (
        <footer className="flyover-foot">
          <button type="button" className="btn" onClick={() => showEditor(null)}>
            Close
          </button>
        </footer>
      ) : (
        footer && <footer className="flyover-foot">{footer}</footer>
      )}
    </section>
  );
}

/** Reports the open editor's unsaved state to the flyover host: its name while dirty, null when clean. */
export function useEditorDirty(name: string | null) {
  useEffect(() => {
    useUi.setState({ editorDirty: name });
    return () => useUi.setState({ editorDirty: null });
  }, [name]);
}

/** SS-R1: a vault-level destructive action stays off until the person types `name` (exact letters, ends trimmed). */
/** Compared as the person sees it: the same letters however they were composed, spaces at the ends ignored. */
const typedForm = (s: string) => s.normalize("NFC").trim();

export function useTyped(name: string | undefined) {
  const [value, setValue] = useState("");
  // A blank name could be matched by typing nothing: such an action never turns on.
  const want = name === undefined ? undefined : typedForm(name);
  return { value, setValue, ok: want === undefined || (want !== "" && typedForm(value) === want) };
}

/** The field `useTyped` checks: "To confirm, type <name>". */
export function TypedField({
  name,
  value,
  onChange,
  disabled,
}: Readonly<{ name: string; value: string; onChange: (v: string) => void; disabled?: boolean }>) {
  return (
    <label className="typed">
      <span>
        To confirm, type <b>{name}</b>
      </span>
      <input
        type="text"
        className="mono"
        value={value}
        disabled={disabled}
        autoComplete="off"
        spellCheck={false}
        onChange={(e) => onChange(e.target.value)}
      />
    </label>
  );
}

/** Destructive confirmation; never `window.confirm`. */
export function Confirm({
  title,
  body,
  action,
  cancel = "Cancel",
  actionsClass,
  tone = "danger",
  ready = true,
  typed,
  onConfirm,
  onClose,
  finalFocus,
}: {
  title: string;
  body?: ReactNode;
  action: string;
  cancel?: string;
  /** SS-R1: the name the person must type before the action turns on (vault-level actions only). */
  typed?: string;
  /** "primary" when the action deletes nothing (Remove remote: the vault and the repository stay). */
  tone?: "danger" | "primary";
  /** False while what the confirm must show is still loading: the action waits for it. */
  ready?: boolean;
  /** Extra class for the button row (the dialog is portaled, so a caller's CSS cannot reach it by ancestor). */
  actionsClass?: string;
  onConfirm: () => Promise<string | null>;
  onClose: () => void;
  /** Where focus goes as it closes, when the element that opened it may be gone by then (Modal's). */
  finalFocus?: () => HTMLElement | boolean;
}) {
  const [err, setErr] = useState<string | null>(null);
  // Pending: a second click must not run the action again.
  const [busy, setBusy] = useState(false);
  const t = useTyped(typed);
  return (
    <Modal title={title} onClose={onClose} finalFocus={finalFocus}>
      {typeof body === "string" ? <p>{body}</p> : body}
      {typed !== undefined && <TypedField name={typed} value={t.value} onChange={t.setValue} disabled={busy} />}
      {err && (
        <p role="alert" className="err">
          {err}
        </p>
      )}
      <div className={actionsClass ? `dlg-actions ${actionsClass}` : "dlg-actions"}>
        <button className="btn" onClick={onClose}>
          {cancel}
        </button>
        <button
          className={`btn btn-${tone}`}
          disabled={busy || !ready || !t.ok}
          onClick={async () => {
            setBusy(true);
            const e = await onConfirm().finally(() => setBusy(false));
            if (e) setErr(e);
            else onClose();
          }}
        >
          {action}
        </button>
      </div>
    </Modal>
  );
}

/** Why a create is disabled (A-08): shown beside the button, and as its tooltip. */
export function BlockedHint({ reason, id }: Readonly<{ reason: string | null; id?: string }>) {
  return reason ? (
    <span id={id} className="hint dim small" role="note">
      {reason}
    </span>
  ) : null;
}

/** "In <vault>": where a create saves, Personal included (never blank; owner R1). A create editor puts it first. */
export function SavedIn({ id }: Readonly<{ id: string | null }>) {
  const name = useHosts(
    (s) => s.vaults.find((x) => x.id === id)?.name ?? (id && s.vault?.id === id ? s.vault.name : null),
  );
  return name ? (
    <span className="hint dim small saved-in" role="note">
      In {name}
    </span>
  ) : null;
}

export type Level = { path: string[]; s: FolderSettingsForm };
export type Inherited<T> = { value: T; from: string } | null;

/** Folder settings from the root down to `folder` in vault `vaultId` (default personal), root first (mirrors core `Vault::chain`). */
export const loadChain = (folder: string[], vaultId?: string | null): Promise<Level[]> =>
  Promise.all(
    folder
      .concat("")
      .map((_, n) => folder.slice(0, n))
      .map(async (path) => ({ path, s: await commands.getFolderSettings(vaultId ?? personalVaultId(), path) })),
  );

export const levelName = (path: string[]) => path[path.length - 1] ?? useHosts.getState().vault?.name ?? "vault root";

/** Nearest folder that sets `key`, as core resolves identity, jump, startup snippet, terminal and the OS probe. */
export function nearest<K extends "identity" | "jump" | "terminal" | "startup_snippet" | "detect_os" | "agent_forward">(
  chain: Level[],
  key: K,
): Inherited<NonNullable<FolderSettingsForm[K]>> {
  for (const l of [...chain].reverse()) {
    const v = l.s[key];
    if (v != null) return { value: v, from: levelName(l.path) };
  }
  return null;
}

/** Like core identity resolution: the nearest folder setting `identity` or `no_identity` decides; value null means none. */
export function inheritedIdentity(chain: Level[]): Inherited<string | null> {
  for (const l of [...chain].reverse()) {
    if (l.s.identity) return { value: l.s.identity, from: levelName(l.path) };
    if (l.s.no_identity) return { value: null, from: levelName(l.path) };
  }
  return null;
}

/** Like core `jump_of`: a host inside its own inherited jump list only hops through the entries before it. */
export function inheritedJump(chain: Level[], hostId: string | null): Inherited<string[]> {
  const j = nearest(chain, "jump");
  const at = j && hostId ? j.value.indexOf(hostId) : -1;
  return j && at >= 0 ? { ...j, value: j.value.slice(0, at) } : j;
}

/** Env merges per name, root first: each name's nearest value (null while sealed) and the folder it came from. */
export function mergedEnv(chain: Level[]): InheritedVar[] {
  const out = new Map<string, InheritedVar>();
  for (const l of chain)
    for (const [name, v] of Object.entries(l.s.env ?? {}))
      if (v) out.set(name, { name, value: v.value, sealed: v.sealed, from: levelName(l.path) });
  return [...out.values()];
}

export const identityName = (id: string | null | undefined) => {
  if (!id) return "None";
  const i = useHosts.getState().identities.find((x) => x.id === id);
  return i ? `${i.label} (${i.auth_type.replace("_", "-")})` : "Unknown identity";
};
export const hostName = (id: string) => useHosts.getState().hosts.find((h) => h.id === id)?.label ?? "Unknown host";
/** An editor section as the boards draw it: a title row over a bordered card (hosts.css .sec-card). */
export function SecCard({ title, children }: Readonly<{ title: string; children: ReactNode }>) {
  const id = useId();
  return (
    <section className="sec-card" aria-labelledby={id}>
      <div className="sec-head">
        <h3 id={id}>{title}</h3>
      </div>
      <div className="sec-body">{children}</div>
    </section>
  );
}

/** Deep equality for the JSON-shaped values a form field holds. */
export const same = (a: unknown, b: unknown) => JSON.stringify(a) === JSON.stringify(b);

/**
 * One inheritable setting. The editor is always live: dimmed while the value is inherited, and
 * an accent bar plus a caption when this level sets it. `reset` (the ↺ button) shows only when set here.
 */
export function InheritRow({
  label,
  own,
  inherited,
  children,
  reset,
  info,
}: {
  label: string;
  own: boolean;
  inherited: Inherited<string>;
  children: ReactNode;
  reset?: () => void;
  /** A More info button after the label (InfoTip). */
  info?: ReactNode;
}) {
  const caption = own
    ? inherited
      ? `overrides ${inherited.from}: ${inherited.value}`
      : "set here"
    : inherited
      ? `from ${inherited.from}`
      : "not set";
  return (
    <div role="group" aria-label={label} className="irow" data-own={own}>
      <span className="irow-label">
        {label}
        {info}
      </span>
      <div className="irow-value">
        <div className="irow-edit" data-dim={!own}>
          {children}
        </div>
        <span className="irow-src">{caption}</span>
      </div>
      {own && reset && (
        <button
          type="button"
          className="btn btn-sm irow-reset"
          aria-label={`Reset ${label} to inherited`}
          title="Reset to inherited"
          onClick={reset}
        >
          Reset
        </button>
      )}
    </div>
  );
}

/** `value` is "" to inherit, NO_IDENTITY for "username only", or an identity id. */
export const NO_IDENTITY = "none";
export function IdentitySelect({
  value,
  onChange,
  label,
  inherited,
  vaultId,
}: {
  value: string;
  onChange: (v: string) => void;
  label: string;
  inherited: Inherited<string>;
  /** The vault of the host or folder being edited: only its identities are offered. */
  vaultId?: string | null;
}) {
  const sameVault = useSameVault(vaultId);
  const identities = useHosts((s) => s.identities).filter(sameVault);
  return (
    <select aria-label={label} value={value} onChange={(e) => onChange(e.target.value)}>
      <option value="">{inherited ? `Inherit: ${inherited.value} (from ${inherited.from})` : "Inherit: none"}</option>
      <option value={NO_IDENTITY}>None — username only</option>
      {identities.map((i) => (
        <option key={i.id} value={i.id}>
          {i.label} ({i.username})
        </option>
      ))}
    </select>
  );
}

/** Form identity fields to the select value, and back. */
export const identityChoice = (f: { identity: string | null; no_identity: boolean }) =>
  f.no_identity ? NO_IDENTITY : (f.identity ?? "");
export const fromIdentityChoice = (v: string) => ({
  identity: v && v !== NO_IDENTITY ? v : null,
  no_identity: v === NO_IDENTITY,
});
/** Save form: an identity equal to the inherited one is stored as inherited. An explicit "none" is always kept. */
export function normaliseIdentity<T extends { identity: string | null; no_identity: boolean }>(
  f: T,
  inh: Inherited<string | null>,
): T {
  return !f.no_identity && f.identity && f.identity === inh?.value ? { ...f, identity: null } : f;
}
/** The inherited identity as a caption/option value. */
export const inheritedIdentityRow = (inh: Inherited<string | null>): Inherited<string> =>
  inh && { value: identityName(inh.value), from: inh.from };

const KEY_TYPES: Record<KeyType, true> = { ed25519: true, rsa4096: true, ecdsa256: true };
/** A `<select>` value that names a key type the backend can generate. */
export const isKeyType = (v: string): v is KeyType => Object.prototype.hasOwnProperty.call(KEY_TYPES, v);

/** Terminal prefs override the inherited ones as a whole (core: nearest wins, no field merge). */
export const TERM_FIELDS = [
  ["font_family", "Font"],
  ["font_size", "Size"],
  ["theme", "Theme"],
  ["term", "TERM"],
  ["encoding", "Encoding"],
] as const;
// Encoding is UTF-8 only, so it never appears in a summary.
export const termText = (t: Record<string, unknown> | null | undefined) =>
  t
    ? TERM_FIELDS.filter(([k]) => k !== "encoding" && t[k] != null)
        .map(([k, l]) => `${l} ${t[k]}`)
        .join(" · ") || "Defaults"
    : "Defaults";

export const EMPTY_TERM: TerminalForm = { theme: null, font_family: null, font_size: null, encoding: null, term: null };
export function TerminalEditor({
  value,
  inherited,
  onChange,
}: Readonly<{
  value: TerminalForm | null;
  inherited: TerminalForm | null;
  onChange: (t: TerminalForm) => void;
}>) {
  const id = useId();
  // Overriding starts from the inherited values, but never copies an inherited encoding.
  const base = value ?? (inherited ? { ...inherited, encoding: null } : EMPTY_TERM);
  const oddEncoding = value?.encoding != null && !/^utf-?8$/i.test(value.encoding);
  return (
    <>
      <div className="term-ed">
        {TERM_FIELDS.map(([k, l]) =>
          k === "theme" ? (
            <ThemeSelect
              key={k}
              value={value?.theme ?? null}
              inherited={value === null ? inherited?.theme : null}
              onChange={(theme) => onChange({ ...base, theme })}
            />
          ) : (
            <label key={k}>
              {l}
              <input
                type={k === "font_size" ? "number" : "text"}
                value={value?.[k] ?? ""}
                placeholder={k === "encoding" ? "UTF-8" : value === null ? String(inherited?.[k] ?? "") : ""}
                // Sessions are UTF-8 end to end (xterm and the PTY bridge); another encoding is not supported.
                readOnly={k === "encoding"}
                aria-describedby={k === "encoding" ? `${id}-note` : undefined}
                onChange={(e) =>
                  onChange({
                    ...base,
                    [k]: e.target.value === "" ? null : k === "font_size" ? Number(e.target.value) : e.target.value,
                  })
                }
              />
            </label>
          ),
        )}
      </div>
      <p id={`${id}-note`} className="hint dim small">
        Applies to new sessions; open tabs keep their settings. Size is 8–32. Default theme: the one set in Settings ›
        General. Encoding is UTF-8 only.
        {oddEncoding && value && (
          <>
            {" "}
            <button type="button" className="link-btn" onClick={() => onChange({ ...value, encoding: null })}>
              Reset encoding to UTF-8
            </button>
          </>
        )}
      </p>
    </>
  );
}

const onOff = (b: boolean) => (b ? "On" : "Off");
/** The OS probe: Inherit / On / Off. Inherited on its own (not with the terminal prefs): nearest folder, then Settings. */
export function DetectOsRow({
  value,
  chain,
  onChange,
}: Readonly<{ value: boolean | null; chain: Level[]; onChange: (v: boolean | null) => void }>) {
  const appDefault = useSettings((s) => s.detectOs);
  const inh = nearest(chain, "detect_os");
  const inherited = inh ? { value: onOff(inh.value), from: inh.from } : { value: onOff(appDefault), from: "Settings" };
  return (
    <InheritRow label="Detect the remote OS" own={value !== null} inherited={inherited} reset={() => onChange(null)}>
      <select
        aria-label="Detect the remote OS"
        value={value === null ? "" : value ? "on" : "off"}
        onChange={(e) => onChange(e.target.value === "" ? null : e.target.value === "on")}
      >
        <option value="">
          Inherit: {inherited.value} (from {inherited.from})
        </option>
        <option value="on">On</option>
        <option value="off">Off</option>
      </select>
    </InheritRow>
  );
}

export const AGENT_WARNING = "Anyone with root on this host can use your agent while you are connected.";

/** Agent forwarding: a checkbox showing the effective value; ticking sets it here, the reset arrow inherits again. */
export function AgentForwardRow({
  value,
  chain,
  onChange,
}: Readonly<{ value: boolean | null; chain: Level[]; onChange: (v: boolean | null) => void }>) {
  const warnId = useId();
  const inh = nearest(chain, "agent_forward");
  const inherited = inh ? { value: onOff(inh.value), from: inh.from } : { value: "Off", from: "default" };
  const on = value ?? inh?.value ?? false;
  return (
    <InheritRow label="Agent forwarding" own={value !== null} inherited={inherited} reset={() => onChange(null)}>
      <label className="check">
        <input
          type="checkbox"
          checked={on}
          aria-describedby={on ? warnId : undefined}
          onChange={(e) => onChange(e.target.checked)}
        />{" "}
        Forward my SSH agent
      </label>
      {on && (
        <p id={warnId} role="note" className="warn">
          {AGENT_WARNING}
        </p>
      )}
    </InheritRow>
  );
}

/** Default (empty) inherits the folder's theme or the Settings default; an unknown stored id stays visible to clear. */
function ThemeSelect(
  p: Readonly<{ value: string | null; inherited?: string | null; onChange: (t: string | null) => void }>,
) {
  // "default" is the only value saved before terminal themes existed; it meant the same as Default.
  const value = p.value === "default" ? null : p.value;
  const unknown = value !== null && !isThemeId(value);
  return (
    <label>
      Theme
      <select value={value ?? ""} onChange={(e) => p.onChange(e.target.value || null)}>
        <option value="">{isThemeId(p.inherited) ? `Inherited: ${THEMES[p.inherited].name}` : "Default"}</option>
        {THEME_IDS.map((t) => (
          <option key={t} value={t}>
            {THEMES[t].name}
          </option>
        ))}
        {unknown && <option value={value}>Unknown (uses default)</option>}
      </select>
    </label>
  );
}

/** Native open-file dialog (granted by `dialog:allow-open`); null when cancelled. */
export async function pickFile(title: string): Promise<string | null> {
  const { open } = await import("@tauri-apps/plugin-dialog");
  const r = await open({ title, multiple: false, directory: false });
  return typeof r === "string" ? r : null;
}

/** Native save-file dialog (granted by `dialog:allow-save`); null when cancelled. */
export async function saveFile(title: string, defaultPath: string): Promise<string | null> {
  const { save } = await import("@tauri-apps/plugin-dialog");
  return (await save({ title, defaultPath })) ?? null;
}

/** Auth type in words; shared by the keychain list and the rail. */
export const AUTH = {
  key: "SSH key",
  password: "password",
  agent: "SSH agent",
  keyboard_interactive: "asks each time",
  none: "username only",
} as const;
