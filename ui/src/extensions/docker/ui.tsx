import { Menu } from "@base-ui/react/menu";
import { Fragment, type ReactNode } from "react";

/** What every Docker component acts with: the session to run on, the Docker command, and where it is shown. */
export type DockerCtx = {
  readonly key: string;
  readonly prefix: string;
  readonly hostId: string | null;
  readonly tabId: string;
  /** Runs an action row and polls again; null on success, else the message. For dialogs, which show it themselves. */
  readonly run: (command: string, args: string[]) => Promise<string | null>;
  /** `run` for a direct button: the message shows in the view's note. */
  readonly act: (command: string, args: string[]) => void;
  /** Shows a message in the view's note ("Copy failed"). */
  readonly say: (msg: string) => void;
};

const svg = (w: number, children: ReactNode) => (
  <svg width={w} height={w} viewBox="0 0 14 14" aria-hidden="true">
    {children}
  </svg>
);
const line = {
  fill: "none",
  stroke: "currentColor",
  strokeWidth: 1.4,
  strokeLinecap: "round",
  strokeLinejoin: "round",
} as const;
/** The boards' icons. */
export const ICON = {
  more: svg(
    14,
    <>
      <circle cx="3" cy="7" r="1.3" fill="currentColor" />
      <circle cx="7" cy="7" r="1.3" fill="currentColor" />
      <circle cx="11" cy="7" r="1.3" fill="currentColor" />
    </>,
  ),
  restart: svg(14, <path d="M11.5 7A4.5 4.5 0 1 1 9.8 3.5M11.5 1.8v2.6H8.9" {...line} />),
  up: svg(14, <path d="M4 2.5v9l7.5-4.5z" {...line} strokeLinecap={undefined} />),
  logs: svg(14, <path d="M2.5 3.5h9M2.5 7h9M2.5 10.5h6" {...line} />),
  shell: svg(
    15,
    <>
      <rect x="1.5" y="2" width="11" height="10" rx="1.5" fill="none" stroke="currentColor" strokeWidth="1.3" />
      <path d="M4 5.5l2 1.5-2 1.5M7.5 9h2.5" {...line} strokeWidth={1.3} />
    </>,
  ),
  full: svg(14, <path d="M8 2h4v4M6 12H2V8M12 2 8 6M2 12l4-4" {...line} strokeWidth={1.5} />),
  eye: svg(
    15,
    <>
      <path
        d="M1 7s2.3-4.2 6-4.2S13 7 13 7s-2.3 4.2-6 4.2S1 7 1 7z"
        fill="none"
        stroke="currentColor"
        strokeWidth="1.3"
      />
      <circle cx="7" cy="7" r="1.8" fill="none" stroke="currentColor" strokeWidth="1.3" />
    </>,
  ),
  down: (
    <svg width="10" height="10" viewBox="0 0 10 10" aria-hidden="true">
      <path d="M2 3.5l3 3 3-3" {...line} />
    </svg>
  ),
  chevron: (
    <svg className="dk-chev" width="12" height="12" viewBox="0 0 12 12" aria-hidden="true">
      <path d="M4 2.5 7.5 6 4 9.5" {...line} strokeWidth={1.6} />
    </svg>
  ),
};

export type Item = {
  readonly id: string;
  readonly label: ReactNode;
  readonly onClick: () => void;
  readonly danger?: boolean;
  readonly disabled?: boolean;
  /** A separator above this item. */
  readonly sep?: boolean;
};

/** A ⋯ (or labelled) menu in the house menu style. */
export function MoreMenu({
  label,
  items,
  trigger = ICON.more,
  className = "dk-ib",
  title = "More",
  footer,
}: {
  label: string;
  items: readonly Item[];
  trigger?: ReactNode;
  className?: string;
  title?: string;
  footer?: ReactNode;
}) {
  return (
    <Menu.Root>
      <Menu.Trigger className={className} aria-label={label} title={title}>
        {trigger}
      </Menu.Trigger>
      <Menu.Portal>
        <Menu.Positioner className="rcard-menu-pos" align="end" sideOffset={3} collisionPadding={0}>
          <Menu.Popup className="rcard-menu dk-menu">
            {items.map((it) => (
              <Fragment key={it.id}>
                {it.sep && <Menu.Separator className="rcard-menu-sep" />}
                <Menu.Item
                  className={it.danger ? "rcard-mi dk-mi dk-danger" : "rcard-mi dk-mi"}
                  disabled={it.disabled}
                  onClick={it.onClick}
                >
                  {it.label}
                </Menu.Item>
              </Fragment>
            ))}
            {footer}
          </Menu.Popup>
        </Menu.Positioner>
      </Menu.Portal>
    </Menu.Root>
  );
}
