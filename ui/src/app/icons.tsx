import { forwardRef, type ButtonHTMLAttributes, type ReactNode } from "react";

/** The A-08 icon set: one entry per table row, 16-unit grid, stroke 1.4, currentColor. */
const GLYPHS = {
  close: <path d="M4 4l8 8M12 4l-8 8" />,
  add: <path d="M8 3v10M3 8h10" />,
  // Refresh, reload, retry and run again share the circular arrow.
  refresh: <path d="M3 8a5 5 0 1 1 1.5 3.5M3 12V8.5h3.5" />,
  // Sync center (title bar): two arrows chasing each other, never Refresh's single arrow.
  sync: <path d="M13 6.5A5 5 0 0 0 3.6 5M3 2.8v2.6h2.6M3 9.5A5 5 0 0 0 12.4 11M13 13.2v-2.6h-2.6" />,
  clock: (
    <>
      <circle cx="8" cy="8" r="5.8" />
      <path d="M8 4.6v3.6l2.4 1.5" />
    </>
  ),
  play: <path d="M5 3.5v9l7-4.5z" />,
  stop: <rect x="4" y="4" width="8" height="8" rx="1" fill="currentColor" />,
  pause: <path d="M6 4v8M10 4v8" />,
  copy: (
    <>
      <rect x="5.5" y="5.5" width="8" height="8" rx="1.5" />
      <path d="M10.5 5.5v-2a1 1 0 0 0-1-1h-6a1 1 0 0 0-1 1v6a1 1 0 0 0 1 1h2" />
    </>
  ),
  edit: <path d="M10.5 3l2.5 2.5L6 12.5H3.5V10z" />,
  reveal: (
    <path d="M2 4.5V12a1 1 0 0 0 1 1h10a1 1 0 0 0 1-1V6a1 1 0 0 0-1-1H8L6.5 3.5H3a1 1 0 0 0-1 1zM6.5 9h4M9 7.5 10.5 9 9 10.5" />
  ),
  upload: <path d="M8 10V2.5M5 5.5l3-3 3 3M2.5 10v2.5a1 1 0 0 0 1 1h9a1 1 0 0 0 1-1V10" />,
  download: <path d="M8 2.5V10M5 7l3 3 3-3M2.5 10v2.5a1 1 0 0 0 1 1h9a1 1 0 0 0 1-1V10" />,
  search: (
    <>
      <circle cx="7" cy="7" r="4.5" />
      <path d="M10.5 10.5 14 14" />
    </>
  ),
  filter: <path d="M2.5 3h11L9.5 8.5V13l-3-1.5v-3z" />,
  more: (
    <g fill="currentColor" stroke="none">
      <circle cx="3.5" cy="8" r="1.4" />
      <circle cx="8" cy="8" r="1.4" />
      <circle cx="12.5" cy="8" r="1.4" />
    </g>
  ),
  maximize: <path d="M9 2.5h4.5V7M7 13.5H2.5V9M13.5 2.5 9 7M2.5 13.5 7 9" />,
  restore: <path d="M7 2.5V7H2.5M9 13.5V9h4.5M7 7 2.5 2.5M9 9l4.5 4.5" />,
  // A remote desktop session's toolbar (M3b G7): its keys menu, clipboard panel and full screen.
  keyboard: (
    <>
      <rect x="1.5" y="4" width="13" height="8.5" rx="1.5" />
      <path d="M4 6.8h.1M6.7 6.8h.1M9.3 6.8h.1M12 6.8h.1M5 9.8h6" />
    </>
  ),
  clipboard: (
    <>
      <rect x="3.5" y="3" width="9" height="11" rx="1.5" />
      <path d="M6 3V2h4v1M6 7h4M6 9.5h4" />
    </>
  ),
  fullscreen: <path d="M2.5 6V2.5H6M10 2.5h3.5V6M13.5 10v3.5H10M6 13.5H2.5V10" />,
  fullscreenExit: <path d="M6 2.5V6H2.5M13.5 6H10V2.5M10 13.5V10h3.5M2.5 10H6v3.5" />,
  list: <path d="M2.5 4h11M2.5 8h11M2.5 12h11" />,
  grid: (
    <>
      <rect x="2.5" y="2.5" width="4.5" height="4.5" rx="1" />
      <rect x="9" y="2.5" width="4.5" height="4.5" rx="1" />
      <rect x="2.5" y="9" width="4.5" height="4.5" rx="1" />
      <rect x="9" y="9" width="4.5" height="4.5" rx="1" />
    </>
  ),
  // Show / hide a panel: the side pane (centre split) and the rail (right split).
  panelSplit: (
    <>
      <rect x="1.5" y="2.5" width="13" height="11" rx="1.5" />
      <path d="M8 2.5v11" />
    </>
  ),
  panelRight: (
    <>
      <rect x="1.5" y="2.5" width="13" height="11" rx="1.5" />
      <path d="M10.5 2.5v11" />
    </>
  ),
  // Notifications (title bar): the bell.
  bell: (
    <>
      <path d="M4 11.2V7a4 4 0 0 1 8 0v4.2l1.3 1.4H2.7z" />
      <path d="M6.6 14.2a1.5 1.5 0 0 0 2.8 0" />
    </>
  ),
  // A toothed cog (owner, board UsabilitySettingsButton), drawn on a 24 grid and scaled to 16; 2.1 there is 1.4 here.
  settings: (
    <g transform="scale(0.6667)" strokeWidth="2.1">
      <path d="M12.22 2h-.44a2 2 0 0 0-2 2v.18a2 2 0 0 1-1 1.73l-.43.25a2 2 0 0 1-2 0l-.15-.08a2 2 0 0 0-2.73.73l-.22.38a2 2 0 0 0 .73 2.73l.15.1a2 2 0 0 1 1 1.72v.51a2 2 0 0 1-1 1.74l-.15.09a2 2 0 0 0-.73 2.73l.22.38a2 2 0 0 0 2.73.73l.15-.08a2 2 0 0 1 2 0l.43.25a2 2 0 0 1 1 1.73V20a2 2 0 0 0 2 2h.44a2 2 0 0 0 2-2v-.18a2 2 0 0 1 1-1.73l.43-.25a2 2 0 0 1 2 0l.15.08a2 2 0 0 0 2.73-.73l.22-.39a2 2 0 0 0-.73-2.73l-.15-.08a2 2 0 0 1-1-1.74v-.5a2 2 0 0 1 1-1.74l.15-.09a2 2 0 0 0 .73-2.73l-.22-.38a2 2 0 0 0-2.73-.73l-.15.08a2 2 0 0 1-2 0l-.43-.25a2 2 0 0 1-1-1.73V4a2 2 0 0 0-2-2z" />
      <circle cx="12" cy="12" r="3" />
    </g>
  ),
  eye: (
    <>
      <path d="M1.5 8S4 3.5 8 3.5 14.5 8 14.5 8 12 12.5 8 12.5 1.5 8 1.5 8z" />
      <circle cx="8" cy="8" r="2" />
    </>
  ),
  eyeOff: (
    <>
      <path d="M1.5 8S4 3.5 8 3.5 14.5 8 14.5 8 12 12.5 8 12.5 1.5 8 1.5 8z" />
      <circle cx="8" cy="8" r="2" />
      <path d="M2.5 2.5l11 11" />
    </>
  ),
  // Remove a row inside an unsaved form (P89): nothing is lost until Save, so not rule 2's text.
  remove: (
    <>
      <circle cx="8" cy="8" r="5.5" />
      <path d="M5.5 8h5" />
    </>
  ),
  // Reorder handle (P89): drag, or Alt+Up / Alt+Down.
  grip: (
    <g fill="currentColor" stroke="none">
      <circle cx="6" cy="4" r="1.1" />
      <circle cx="10" cy="4" r="1.1" />
      <circle cx="6" cy="8" r="1.1" />
      <circle cx="10" cy="8" r="1.1" />
      <circle cx="6" cy="12" r="1.1" />
      <circle cx="10" cy="12" r="1.1" />
    </g>
  ),
  // More info (P89): opens a tooltip.
  info: (
    <>
      <circle cx="8" cy="8" r="6" />
      <path d="M8 7.2v3.6M8 5.1v.1" />
    </>
  ),
  // Seal / unseal a value (P94), aria-pressed: open padlock while plain, filled closed padlock while sealed.
  unlock: (
    <>
      <rect x="3" y="7" width="10" height="7" rx="1.5" />
      <path d="M5.5 7V5a2.5 2.5 0 0 1 4.9-.7" />
    </>
  ),
  lock: (
    <>
      <rect x="3" y="7" width="10" height="7" rx="1.5" fill="currentColor" />
      <path d="M5.5 7V5a2.5 2.5 0 0 1 5 0v2" />
    </>
  ),
  // Decoration, not an A-08 action: a folder row in a host tree (P69).
  folder: <path d="M2 4.5V12a1 1 0 0 0 1 1h10a1 1 0 0 0 1-1V6a1 1 0 0 0-1-1H8L6.5 3.5H3a1 1 0 0 0-1 1z" />,
  // New folder: the folder with a plus, so it never reads as the New… menu's bare plus beside it.
  folderAdd: (
    <path d="M2 4.5V12a1 1 0 0 0 1 1h10a1 1 0 0 0 1-1V6a1 1 0 0 0-1-1H8L6.5 3.5H3a1 1 0 0 0-1 1zM8 7v4M6 9h4" />
  ),
  // Menu item leads only (A-08: these verbs stay text on buttons): delete, pin, split down.
  trash: (
    <path d="M2.5 4.5h11M6 4.5V3h4v1.5M4 4.5l.7 8.6a1 1 0 0 0 1 .9h4.6a1 1 0 0 0 1-.9l.7-8.6M6.8 7v4.5M9.2 7v4.5" />
  ),
  pin: <path d="M6 2.5h4M6.8 2.5v4L4.5 9h7L9.2 6.5v-4M8 9v4.5" />,
  // Menu item leads only (MENU_ICON): cut, paste, copy a link, copy or move to another vault, reopen what closed.
  cut: (
    <>
      <circle cx="4.5" cy="11.5" r="2" />
      <circle cx="11.5" cy="11.5" r="2" />
      <path d="M6 10 12 2.5M10 10 4 2.5" />
    </>
  ),
  paste: (
    <>
      <rect x="3" y="3" width="10" height="11" rx="1.5" />
      <path d="M6 3V2h4v1M6 7h4M6 10h4" />
    </>
  ),
  link: (
    <path d="M7 9a2.5 2.5 0 0 0 3.5 0l2-2a2.5 2.5 0 0 0-3.5-3.5L8 4.5M9 7a2.5 2.5 0 0 0-3.5 0l-2 2A2.5 2.5 0 0 0 7 12.5l1-1" />
  ),
  copyTo: (
    <>
      <rect x="2" y="4.5" width="7" height="7" rx="1.5" />
      <path d="M10.5 8H14M12 6l2 2-2 2" />
    </>
  ),
  moveTo: <path d="M2 8h8M7.5 5.5 10 8l-2.5 2.5M13 3v10" />,
  undo: <path d="M5 3.5 2.5 6 5 8.5M2.5 6H10a3.5 3.5 0 0 1 0 7H6.5" />,
  panelDown: (
    <>
      <rect x="1.5" y="2.5" width="13" height="11" rx="1.5" />
      <path d="M1.5 8h13" />
    </>
  ),
  // Decoration: a disclosure's chevron (points right; CSS turns it down when open).
  chevron: <path d="M6 3.5 10.5 8 6 12.5" />,
  chevronDown: <path d="M3.5 6 8 10.5 12.5 6" />,
  // Collapse / expand the left tab bar: a panel with its left column, and an arrow pointing the way it goes.
  barCollapse: (
    <>
      <rect x="1.5" y="2.5" width="13" height="11" rx="1.5" />
      <path d="M5.5 2.5v11M10.5 6 8.5 8l2 2" />
    </>
  ),
  barExpand: (
    <>
      <rect x="1.5" y="2.5" width="13" height="11" rx="1.5" />
      <path d="M5.5 2.5v11M8.5 6l2 2-2 2" />
    </>
  ),
  key: (
    <>
      <circle cx="5.5" cy="10.5" r="3" />
      <path d="M7.7 8.3 13 3m-2 2 1.6 1.6M9.6 6.4l1.4 1.4" />
    </>
  ),
  home: <path d="M2.5 7 8 2.5 13.5 7v6.5h-11z" />,
  // Status cells (not buttons): check, cross, spinner.
  check: <path d="M3 8.5 6.5 12 13 4.5" />,
  cross: <path d="M4 4l8 8M12 4l-8 8" />,
  spinner: <path d="M8 2a6 6 0 1 1-6 6" />,
  // Status: received over the local network (M3Nearby's chip).
  network: (
    <>
      <circle cx="8" cy="12" r="1.2" />
      <path d="M5 9.2a4.2 4.2 0 0 1 6 0M2.6 6.6a7.6 7.6 0 0 1 10.8 0" />
    </>
  ),
  // Status: a change that isn't verified (M3Review's Unverified and Accepted tags).
  shieldAlert: (
    <>
      <path d="M8 1.8l5 2v4c0 3.2-2.2 5.3-5 6.4-2.8-1.1-5-3.2-5-6.4v-4z" />
      <path d="M8 5.2v3.3M8 10.6v.1" />
    </>
  ),
  // Status: a verified change (M3Review's Verified tag).
  shieldOk: (
    <>
      <path d="M8 1.8l5 2v4c0 3.2-2.2 5.3-5 6.4-2.8-1.1-5-3.2-5-6.4v-4z" />
      <path d="M5.6 8.2l1.7 1.7 3.2-3.4" />
    </>
  ),
  // Status: a security-relevant change (M3Review's amber flag).
  warn: (
    <>
      <path d="M8 2.2l6.2 11H1.8z" />
      <path d="M8 6.5v3M8 11.4v.1" />
    </>
  ),
  // Status: a field's inline error (with its text).
  alert: (
    <>
      <circle cx="8" cy="8" r="6" />
      <path d="M8 4.8v4M8 11.2v.1" />
    </>
  ),
} satisfies Record<string, ReactNode>;

export type IconName = keyof typeof GLYPHS;

/** 14 px in buttons, 16 in the title bar (A-08). The button carries the name. */
export function Icon({ name, size = 14, className }: { name: IconName; size?: 14 | 16; className?: string }) {
  return (
    <svg
      className={className ? `icon ${className}` : "icon"}
      width={size}
      height={size}
      viewBox="0 0 16 16"
      fill="none"
      stroke="currentColor"
      strokeWidth="1.4"
      strokeLinecap="round"
      strokeLinejoin="round"
      aria-hidden="true"
      data-icon={name}
    >
      {GLYPHS[name]}
    </svg>
  );
}

type IconButtonProps = Omit<ButtonHTMLAttributes<HTMLButtonElement>, "children" | "aria-label" | "title"> & {
  icon: IconName;
  /** The verb (toolbar) or verb + the row's object (per-row): the aria-label and tooltip (P64). */
  label: string;
  /** Appended to the tooltip only: `Close tab (Ctrl+W)`. */
  shortcut?: string;
  /** Title bar: a 30 px target and a 16 px icon. */
  bar?: boolean;
};

/** An icon-only button (A-08): 28 × 28 (30 in the title bar), aria-label + matching tooltip. */
export const IconButton = forwardRef<HTMLButtonElement, IconButtonProps>(function IconButton(
  { icon, label, shortcut, bar, className, type = "button", ...rest },
  ref,
) {
  const cls = ["ibtn", bar && "ibtn-bar", className].filter(Boolean).join(" ");
  return (
    <button
      {...rest}
      ref={ref}
      type={type}
      className={cls}
      aria-label={label}
      title={shortcut ? `${label} (${shortcut})` : label}
    >
      <Icon name={icon} size={bar ? 16 : 14} />
    </button>
  );
});
