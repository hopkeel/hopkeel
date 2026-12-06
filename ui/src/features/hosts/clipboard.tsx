import { useEffect, useState, type KeyboardEvent } from "react";
import { commands, type HostSummary } from "../../bindings";
import { isAppError } from "../../app/guards";
import type { MenuItem } from "../../app/ItemMenu";
import { IS_MAC } from "../../app/platform";
import { errText, useHosts } from "../../state/hosts";
import { useUi } from "../../state/ui";
import { moveFolderTo, moveHostsTo, within } from "./moves";
import { MENU_ICON } from "../../app/menuIcons";

/** File-explorer Cut / Copy / Paste of hosts and folders (P81, P82), marked in `vault` (the vault in view then). */
export type Clip = {
  mode: "cut" | "copy";
  hosts: readonly string[];
  folders: readonly (readonly string[])[];
  vault: string;
};
/** A copy or move between vaults for the confirm (owner R3): what, from where, and where to when already known (a
 * Paste); without `dest` the picker asks. */
export type CopyMove = {
  mode: "copy" | "move";
  from: string;
  hosts: readonly string[];
  folders: readonly (readonly string[])[];
  dest?: { vault: string; path: readonly string[] };
};
/** What a Paste lands on: a folder (the tree; [] is the top level) or a host row (into that host's folder). */
export type PasteAt = { folder: readonly string[]; host?: string };

export const CUT_DESC = "Cut — paste to move";
export const KEYS = IS_MAC ? { x: "⌘X", c: "⌘C", v: "⌘V" } : { x: "Ctrl+X", c: "Ctrl+C", v: "Ctrl+V" };
const ARIA_MOD = IS_MAC ? "Meta" : "Control";
const same = (a: readonly string[], b: readonly string[]) => a.join("/") === b.join("/");
const parent = (f: readonly string[]) => f.slice(0, -1);
const n = (count: number, one: string) => `${count} ${one}${count === 1 ? "" : "s"}`;

/** Where Paste is offered: never on a cut item itself, nor in a marked folder or below it (it can't go into itself). */
export function pasteShown(clip: Clip | null, at: PasteAt): boolean {
  if (!clip) return false;
  if (at.host && clip.mode === "cut" && clip.hosts.includes(at.host)) return false;
  return !clip.folders.some((f) => within([...at.folder], [...f]));
}

/** The "1 folder copied" / "3 hosts copied" status line; empty unless something is copied. */
export function copiedText(clip: Clip | null): string {
  if (clip?.mode !== "copy") return "";
  const parts = [
    clip.folders.length ? n(clip.folders.length, "folder") : "",
    clip.hosts.length ? n(clip.hosts.length, "host") : "",
  ];
  return `${parts.filter(Boolean).join(" and ")} copied`;
}

/**
 * Why pasting `clip` into `target` must be refused, or null. `folders` lists every folder that exists; `root` names the
 * top level. A folder never goes into itself or below it; a cut folder never lands on a same-named folder (P82).
 */
export function pasteRefusal(
  clip: Clip,
  target: readonly string[],
  folders: readonly string[],
  root: string,
): string | null {
  const inside = clip.folders.find((f) => within([...target], [...f]));
  if (inside) return `Can't paste ${inside.join("/")} into ${target.join("/")} — that's inside it.`;
  if (clip.mode !== "cut") return null;
  // Without case: on a case-insensitive file system DB and db are one folder (the backend refuses it too).
  const lower = (p: readonly string[]) => p.map((x) => x.toLowerCase());
  const taken = (to: string[]) => folders.some((x) => within(lower(x.split("/")), lower(to)));
  const clash = clip.folders.find((f) => !same(parent(f), target) && taken([...target, ...f.slice(-1)]));
  return clash ? `${target.join("/") || root} already has a folder named ${clash[clash.length - 1]}.` : null;
}

/** Cmd/Ctrl+X, C or V (no other modifier), else null. */
export function clipKey(e: KeyboardEvent): "x" | "c" | "v" | null {
  if (!(IS_MAC ? e.metaKey : e.ctrlKey) || e.altKey || e.shiftKey || (IS_MAC ? e.ctrlKey : e.metaKey)) return null;
  const k = e.key.toLowerCase();
  // Text selected in the page keeps the browser's own copy.
  if (window.getSelection?.()?.isCollapsed === false) return null;
  return k === "x" || k === "c" || k === "v" ? k : null;
}

/**
 * The clipboard of the Hosts tab. It forgets what it marked when that is gone from the vault (deleted, moved away by a
 * reload) and on lock; `follow` is the tab's own "a folder moved" handler.
 */
export function useHostClipboard({
  hosts,
  here,
  personal,
  foldersOf,
  follow,
  onError,
  onNotice,
  onCopyMove,
}: {
  hosts: readonly HostSummary[];
  /** The vault in view (one vault at a time): what is marked comes from it, a Paste lands in it. Null while unknown. */
  here: string | null;
  /** The personal vault's id: inside a team vault Paste stays out, as before (no moves there). */
  personal: string | null;
  /** Every folder that exists in vault `id`, as "a/b" paths. */
  foldersOf: (id: string) => readonly string[];
  follow: (from: string[], to: string[]) => void;
  onError: (msg: string | null) => void;
  /** A move that worked but has something to say (a view still filters on the old path). */
  onNotice: (msg: string) => void;
  /** Copy to… / Move to…, and a Paste in another vault: the confirm takes over (never a silent paste). */
  onCopyMove: (req: CopyMove) => void;
}) {
  const [clip, setClip] = useState<Clip | null>(null);
  const locks = useUi((s) => s.locks);
  const root = useHosts((s) => s.vault?.name) ?? "the top level";
  // Adjusted during render, as the tab's selection is: a lock, or a marked item gone from the listing. Switching the
  // vault in view keeps it: a Paste in another vault opens the confirm.
  const [seenLocks, setSeenLocks] = useState(locks);
  const live =
    !clip ||
    (clip.hosts.every((id) => hosts.some((h) => h.id === id)) &&
      clip.folders.every((f) => foldersOf(clip.vault).some((x) => within(x.split("/"), [...f]))));
  if (seenLocks !== locks || !live) {
    setSeenLocks(locks);
    setClip(null);
  }

  const mark = (mode: Clip["mode"], sel: Pick<Clip, "hosts" | "folders">) => {
    if (!here) return;
    onError(null);
    setClip({ mode, ...sel, vault: here });
  };

  async function paste(target: readonly string[]) {
    if (!clip || !here) return;
    if (clip.vault !== here) {
      const { mode, hosts: h, folders: f, vault } = clip;
      return onCopyMove({
        mode: mode === "cut" ? "move" : "copy",
        from: vault,
        hosts: h,
        folders: f,
        dest: { vault: here, path: target },
      });
    }
    // Inside a team vault there is no paste, as before (no moves there); the key does nothing.
    if (here !== personal) return;
    await pasteIn(clip, target);
  }

  /** Copies or moves `c` into folder `target` of its own vault (Paste, or the picker's same-vault choice). */
  async function pasteIn(c: Clip, target: readonly string[]) {
    const why = pasteRefusal(c, target, foldersOf(c.vault), root);
    if (why) return onError(why);
    onError(null);
    const to = [...target];
    if (c.mode === "copy") {
      try {
        await commands.copyEntries(
          c.vault,
          [...c.hosts],
          c.folders.map((f) => [...f]),
          to,
        );
      } catch (e) {
        // A folder that exists only in this tab has nothing stored to copy.
        onError(
          isAppError(e) && e.kind === "NotFound" ? "There is nothing saved in that folder to copy yet." : errText(e),
        );
      }
      await useHosts.getState().refresh();
      return;
    }
    // Cut: the clipboard clears even when part of the paste fails; what stays where it was is said. Only its own
    // mark: the picker's same-vault move leaves an unrelated mark alone (review F7).
    setClip((cur) => (cur === c ? null : cur));
    const msgs: string[] = [];
    const notes: string[] = [];
    for (const f of c.folders) {
      if (same(parent(f), to)) continue;
      const r = await moveFolderTo([...f], to, c.vault);
      // With `to` the move worked, and its msg is a note; without it the msg is the failure.
      if (r.msg) (r.to ? notes : msgs).push(r.msg);
      if (r.to) follow([...f], r.to);
    }
    if (c.hosts.length) {
      // moveHostsTo names the personal vault by its absence.
      const r = await moveHostsTo([...c.hosts], to, c.vault === personal ? undefined : c.vault);
      if (r) msgs.push(r);
    }
    onError(msgs.join(" ") || null);
    if (notes.length) onNotice(notes.join(" "));
  }

  return {
    clip,
    copied: copiedText(clip),
    cut: (sel: Pick<Clip, "hosts" | "folders">) => mark("cut", sel),
    copy: (sel: Pick<Clip, "hosts" | "folders">) => mark("copy", sel),
    paste,
    pasteIn,
    /** Whether Paste works at `at` in the vault in view: always across vaults (the confirm opens); inside the personal
     * vault where `pasteShown` allows it; never inside a team vault (no moves there, as before). */
    canPaste: (at: PasteAt) => !!clip && !!here && (clip.vault !== here || (here === personal && pasteShown(clip, at))),
    /** Copy to… / Move to… for `sel`, marked in the vault in view: the picker asks where. */
    send: (mode: CopyMove["mode"], sel: Pick<Clip, "hosts" | "folders">) => {
      if (here) onCopyMove({ mode, from: here, ...sel });
    },
    clear: () => setClip(null),
    isCut: (x: { host?: string; folder?: readonly string[] }) =>
      clip?.mode === "cut" &&
      (x.host ? clip.hosts.includes(x.host) : !!x.folder && clip.folders.some((f) => same(f, x.folder ?? []))),
  };
}
export type HostClipboard = ReturnType<typeof useHostClipboard>;

/** Cut, Copy, (where it can work) Paste, then Copy to… and Move to… (owner R3), for a row's or a folder's item list.
 * `what` names a multi-selection. */
export function clipItems({
  what,
  onCut,
  onCopy,
  onPaste,
  onSend,
}: {
  what?: string;
  onCut?: () => void;
  onCopy?: () => void;
  /** Left out when Paste can't work here. */
  onPaste?: () => void;
  /** Copy to… / Move to…: the picker. */
  onSend?: (mode: CopyMove["mode"]) => void;
}): MenuItem[] {
  const icon = { x: MENU_ICON.cut, c: MENU_ICON.copy, v: MENU_ICON.paste } as const;
  const item = (id: "x" | "c" | "v", label: string, onClick?: () => void): MenuItem[] =>
    onClick
      ? [{ id: `clip-${id}`, label, icon: icon[id], onClick, kbd: KEYS[id], keys: `${ARIA_MOD}+${id.toUpperCase()}` }]
      : [];
  const send = (mode: CopyMove["mode"], verb: string): MenuItem[] =>
    onSend
      ? [
          {
            id: `${mode}-to`,
            label: what ? `${verb} ${what} to…` : `${verb} to…`,
            icon: mode === "copy" ? MENU_ICON.copyTo : MENU_ICON.moveTo,
            onClick: () => onSend(mode),
          },
        ]
      : [];
  return [
    ...item("x", what ? `Cut ${what}` : "Cut", onCut),
    ...item("c", what ? `Copy ${what}` : "Copy", onCopy),
    ...item("v", "Paste", onPaste),
    ...send("copy", "Copy"),
    ...send("move", "Move"),
  ];
}

/** The palette's Cut, Copy and Paste (P87): what each would do on the Hosts tab right now; absent when it can't. */
type ClipActions = { cut?: () => void; copy?: () => void; paste?: () => void };
let actions: ClipActions = {};
export const clipActions = (): Readonly<ClipActions> => actions;

/**
 * Publishes the tab's Cut / Copy / Paste for the palette: `marked` is what Cut and Copy take (the selection), `target`
 * where Paste lands (the folder open in the tab). The tab stays mounted, so this lives as long as it does.
 */
export function useClipActions(clip: HostClipboard, marked: Pick<Clip, "hosts" | "folders"> | null, target: string[]) {
  // Every render: the closures read this render's selection.
  useEffect(() => {
    actions = {
      cut: marked ? () => clip.cut(marked) : undefined,
      copy: marked ? () => clip.copy(marked) : undefined,
      paste: clip.canPaste({ folder: target }) ? () => void clip.paste(target) : undefined,
    };
  });
  useEffect(
    () => () => {
      actions = {};
    },
    [],
  );
}
