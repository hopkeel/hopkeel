import { Menu } from "@base-ui/react/menu";
import { Fragment, type ReactNode } from "react";
import { Icon } from "../../app/icons";
import { useMenu } from "../../app/menus";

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

const line = {
  fill: "none",
  stroke: "currentColor",
  strokeWidth: 1.4,
  strokeLinecap: "round",
  strokeLinejoin: "round",
} as const;
/** The boards' icons. */
export const ICON = {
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
  trigger = <Icon name="more" />,
  className = "ibtn dk-ib",
  title,
  footer,
}: {
  label: string;
  items: readonly Item[];
  trigger?: ReactNode;
  className?: string;
  title?: string;
  footer?: ReactNode;
}) {
  const menu = useMenu();
  return (
    <Menu.Root {...menu.root}>
      <Menu.Trigger className={className} aria-label={label} title={title ?? label}>
        {trigger}
      </Menu.Trigger>
      <Menu.Portal>
        <Menu.Positioner className="rcard-menu-pos" align="end" sideOffset={3} collisionPadding={0}>
          <Menu.Popup finalFocus={menu.finalFocus} className="rcard-menu dk-menu">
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
