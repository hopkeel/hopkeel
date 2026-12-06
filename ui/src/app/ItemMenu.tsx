import { Menu } from "@base-ui/react/menu";
import {
  Fragment,
  useEffect,
  useId,
  useRef,
  useState,
  type KeyboardEvent,
  type MouseEvent,
  type ReactNode,
} from "react";
import { claimMenu, menuReplaced, releaseMenu, viaBackdrop } from "./menus";
import { Icon, type IconName } from "./icons";

/** One action in a surface's item list: its ⋯ menu and its context menu render from the same list (A-09). */
export type MenuItem = {
  readonly id: string;
  readonly label: string;
  readonly onClick: () => void;
  /** The shortcut shown on the right ("Del", "Ctrl+X"). */
  readonly kbd?: string;
  /** `aria-keyshortcuts` for it ("Delete", "Control+X"). */
  readonly keys?: string;
  readonly danger?: boolean;
  /** Greyed out, with this reason as visible text under the label (P88). Prefer leaving the item out (A-09). */
  readonly disabled?: string;
  /** A separator above this item. */
  readonly sep?: boolean;
  /** Shown after the label (Docker's Clean up sizes); the label alone names the item. */
  readonly extra?: ReactNode;
  /** Its leading icon, when the label's verb doesn't pick the right one (`menuIcon`); null for none. */
  readonly icon?: IconName | null;
};

/** A menu item's leading icon by its label's verb (owner, 2026-12-05), so every menu gets one without each list
 * naming it; first match wins. A verb with no fitting glyph gets none, and its label still lines up. */
const VERB_ICONS: readonly [RegExp, IconName][] = [
  [/settings…?$/i, "settings"],
  [/^(Edit|Rename)\b/, "edit"],
  [/^(Delete|Remove|Discard|Revoke)\b/, "trash"],
  [/^Copy\b/, "copy"],
  [/^Close\b/, "close"],
  [/^(Connect|Reconnect|Start|Resume|Unpause|Run)\b/, "play"],
  [/^Stop\b/, "stop"],
  [/^Pause\b/, "pause"],
  [/^(Retry|Refresh|Reopen)\b/, "refresh"],
  [/^Sync\b/, "sync"],
  [/^Split right\b/, "panelSplit"],
  [/^Split down\b/, "panelDown"],
  [/^New folder\b/, "folderAdd"],
  [/^(New|Add)\b/, "add"],
  [/^(Show in|Browse files)\b/, "reveal"],
  [/^Upload\b/, "upload"],
  [/^(Download|Save output)\b/, "download"],
  [/^Find\b/, "search"],
  [/^(View|Review)\b/, "eye"],
  [/^Hide\b/, "eyeOff"],
  [/^(Pin|Unpin)\b/, "pin"],
];
export const menuIcon = (label: string): IconName | null => VERB_ICONS.find(([re]) => re.test(label))?.[1] ?? null;

/** A menu item's leading icon, in the 14 px slot every item keeps on its left (CSS); nothing for none. */
export const MenuIcon = ({ name }: { name: IconName | null }) =>
  name ? <Icon name={name} className="mi-icon" /> : null;

/** Where the open menu is anchored: the pointer (a right-click) or the focused element (Shift+F10, the Menu key). */
type At = { x: number; y: number; el: HTMLElement | null; byKey: boolean };
const asEl = (t: EventTarget | null) => (t instanceof HTMLElement ? t : null);
/** Focus sits on an element outside the closing menu's popup (an item put it there), not on the page body. */
export const focusLeft = (popup: HTMLElement | null) => {
  const a = document.activeElement;
  return a instanceof HTMLElement && a !== document.body && !popup?.contains(a);
};
/** A key event as both React and the DOM give it (a terminal's key handler gets the DOM's). */
type Mods = "shiftKey" | "ctrlKey" | "altKey" | "metaKey";
type MenuKeyEvent = Pick<KeyboardEvent<Element>, "key" | Mods | "preventDefault"> & {
  readonly target: EventTarget | null;
};
/** Exactly Shift+F10 or the bare Menu key: what opens a context menu from the keyboard (A-09). Any other modifier
 * leaves the key alone, so a terminal's shell still gets it (A-06). */
export const isMenuKey = (e: Pick<MenuKeyEvent, "key" | Mods>) =>
  !e.ctrlKey && !e.altKey && !e.metaKey && (e.key === "ContextMenu" ? !e.shiftKey : e.shiftKey && e.key === "F10");

/**
 * State for a surface's item menus, in the one-menu registry. A list keeps one of these for all its rows and names
 * the row by `id` (one row's menu open at a time); a single surface leaves `id` out. Spread `onContextMenu(id)` on
 * the row (or card, or blank area) and call `onKey(id, e)` from its keydown; with a ⋯ trigger the keys press it,
 * without one the menu opens at the row.
 */
export function useItemMenu(
  /** Where focus goes when the menu closes, when the surface knows better than the row it opened on (a terminal's
   * hidden input); false leaves focus where an item put it. */
  back?: () => HTMLElement | false,
) {
  const key = useId();
  const [openFor, setOpenFor] = useState<string | null>(null);
  const [at, setAt] = useState<At | null>(null);
  const triggers = useRef<Record<string, HTMLButtonElement | null>>({});
  // R-05: a surface unmounted while its menu is open gives the registry back.
  useEffect(() => () => releaseMenu(key), [key]);
  // The open row, for a close that arrives after another row's menu opened.
  const cur = useRef<string | null>(null);
  const set = (id: string | null) => {
    cur.current = id;
    setOpenFor(id);
  };
  const show = (id: string) => {
    claimMenu(key, () => set(null));
    set(id);
  };
  return {
    key,
    openFor,
    at,
    back,
    /** Whether another row of this list holds the menu now (its close must leave focus in that one). */
    replacedBy: (id: string) => cur.current !== null && cur.current !== id,
    /** Row `id`'s ⋯ trigger, if it has one. */
    trigger: (id: string) => triggers.current[id] ?? null,
    /** The ref for row `id`'s ⋯ trigger. */
    triggerRef: (id: string) => (el: HTMLButtonElement | null) => {
      triggers.current[id] = el;
    },
    /** Base UI's own open/close of row `id`'s menu (the ⋯ trigger, Esc, an item, an outside press). */
    onOpenChange: (id: string) => (o: boolean) => {
      if (o) {
        setAt(null);
        return show(id);
      }
      // Only this row's own menu: a close that lands after another row's menu opened leaves that one alone.
      if (cur.current !== id) return;
      releaseMenu(key);
      set(null);
    },
    /** A right-click on row `id`: opens its menu at the pointer (whole pixels). */
    onContextMenu:
      (id = "") =>
      (e: MouseEvent<Element>) => {
        if (viaBackdrop(e)) return;
        e.preventDefault();
        setAt({ x: Math.round(e.clientX), y: Math.round(e.clientY), el: asEl(e.currentTarget), byKey: false });
        show(id);
      },
    /** Shift+F10 or the Menu key on focused row `id`: opens its menu there; true when it did. */
    onKey: (id: string, e: MenuKeyEvent) => {
      if (!isMenuKey(e)) return false;
      e.preventDefault();
      // Through the trigger, so the menu opens as from the keyboard: its first item takes focus.
      const t = triggers.current[id];
      if (t) t.click();
      else {
        // At the focused element: the row itself, or the row's own button that took the keys.
        setAt({ x: 0, y: 0, el: asEl(e.target), byKey: true });
        show(id);
      }
      return true;
    },
  };
}
export type ItemMenuState = ReturnType<typeof useItemMenu>;

/** Why a greyed item is greyed: visible text under its label, inside the item, which names it with
 * `aria-describedby={id}` (P88; WebKit shows no tooltip on a disabled item). Every menu uses this one markup. */
export function MenuNote({ id, children }: { id: string; children: ReactNode }) {
  return (
    <span id={id} className="menu-note dim small">
      {children}
    </span>
  );
}

const VARIANTS = {
  menu: { pos: "menu-pos", popup: "menu", item: "menu-item", sep: "menu-sep", side: 4 },
  card: { pos: "rcard-menu-pos", popup: "rcard-menu", item: "rcard-mi", sep: "rcard-menu-sep", side: 3 },
} as const;

/**
 * A surface's menu, from its item list. With `label`, a ⋯ trigger opens it under itself; a right-click opens the same
 * menu at the pointer, and the keys at the trigger (or at the row, without one).
 */
export function ItemMenu({
  m,
  id = "",
  items,
  label,
  menuLabel,
  variant = "menu",
  triggerClass,
  popupClass,
  itemClass,
  heading,
  alignOffset,
  align,
  collisionPadding = 0,
  stopClick,
  trigger,
  title,
  children,
}: {
  m: ItemMenuState;
  /** Which row of the list this menu belongs to. */
  id?: string;
  items: readonly MenuItem[];
  /** The ⋯ trigger's name ("Actions for db-1"); without it the menu has no trigger. */
  label?: string;
  /** The popup's name when there is no trigger to name it. */
  menuLabel?: string;
  variant?: keyof typeof VARIANTS;
  triggerClass?: string;
  popupClass?: string;
  itemClass?: string;
  /** A line above the items (the rail card's provider). */
  heading?: string;
  alignOffset?: number;
  /** The menu's edge against its trigger's: end by default (a ⋯ at a row's end); start for a text button at the left. */
  align?: "start" | "end";
  collisionPadding?: number;
  /** The trigger's click stays off the row (rows select on click). */
  stopClick?: boolean;
  /** The trigger's content when it is not ⋯ (a text button such as "Clean up ▾"). */
  trigger?: ReactNode;
  /** The trigger's tooltip, when it differs from its name. */
  title?: string;
  /** After the items (a footer). */
  children?: ReactNode;
}) {
  const v = VARIANTS[variant];
  const uid = useId();
  const popup = useRef<HTMLDivElement>(null);
  const open = m.openFor === id;
  const { at } = m;
  const pointer = at && !at.byKey;
  const anchor = pointer
    ? { getBoundingClientRect: () => new DOMRect(at.x, at.y, 0, 0) }
    : label
      ? undefined
      : (at?.el ?? undefined);
  return (
    // A right-click on the open menu's backdrop bubbles here through the portal, wherever the menu sits in the tree:
    // hand it to what is under the pointer (`viaBackdrop`). `display: contents` keeps the wrapper out of layout.
    <span className="item-menu" onContextMenu={(e) => void viaBackdrop(e)}>
      <Menu.Root
        open={open}
        onOpenChange={m.onOpenChange(id)}
        // Opened from the keyboard with no trigger to press: start on the first enabled item, as a trigger's menu does.
        onOpenChangeComplete={(o) => {
          if (o && at?.byKey && !label)
            popup.current?.querySelector<HTMLElement>('[role="menuitem"]:not([aria-disabled="true"])')?.focus();
        }}
      >
        {label && (
          <Menu.Trigger
            ref={m.triggerRef(id)}
            className={triggerClass ?? "ibtn"}
            aria-label={label}
            title={title ?? label}
            onClick={stopClick ? (e) => e.stopPropagation() : undefined}
          >
            {trigger ?? <Icon name="more" />}
          </Menu.Trigger>
        )}
        <Menu.Portal>
          <Menu.Positioner
            className={v.pos}
            anchor={anchor}
            side="bottom"
            align={pointer || !label ? "start" : (align ?? "end")}
            sideOffset={pointer ? 2 : v.side}
            alignOffset={pointer ? 0 : alignOffset}
            collisionPadding={pointer ? 4 : collisionPadding}
          >
            <Menu.Popup
              ref={popup}
              className={popupClass ? `${v.popup} ${popupClass}` : v.popup}
              aria-label={label ? undefined : menuLabel}
              // Back to the trigger, else to the row the menu opened on, unless another menu replaced it or an item
              // already moved focus out of the menu (an inline rename field): taking it back would blur and end that.
              finalFocus={() =>
                menuReplaced(m.key) || m.replacedBy(id) || focusLeft(popup.current)
                  ? false
                  : m.back
                    ? m.back()
                    : (m.trigger(id) ?? at?.el ?? true)
              }
            >
              {heading && (
                <>
                  <div className="rcard-menu-label">{heading}</div>
                  <Menu.Separator className={v.sep} />
                </>
              )}
              {items.map((it) => (
                <Fragment key={it.id}>
                  {it.sep && <Menu.Separator className={v.sep} />}
                  <Menu.Item
                    className={[v.item, itemClass, it.danger && "danger"].filter(Boolean).join(" ")}
                    disabled={!!it.disabled}
                    aria-label={it.disabled ? it.label : undefined}
                    aria-describedby={it.disabled ? `${uid}-${it.id}` : undefined}
                    aria-keyshortcuts={it.keys}
                    onClick={it.onClick}
                  >
                    <MenuIcon name={it.icon === undefined ? menuIcon(it.label) : it.icon} />
                    {it.label}
                    {it.extra}
                    {it.kbd && <kbd aria-hidden="true">{it.kbd}</kbd>}
                    {it.disabled && <MenuNote id={`${uid}-${it.id}`}>{it.disabled}</MenuNote>}
                  </Menu.Item>
                </Fragment>
              ))}
              {children}
            </Menu.Popup>
          </Menu.Positioner>
        </Menu.Portal>
      </Menu.Root>
    </span>
  );
}
