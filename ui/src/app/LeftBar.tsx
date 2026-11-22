import { useEffect, useRef, useState, type KeyboardEvent } from "react";
import { setSetting, useSettings } from "../state/tabs";
import { VaultMenu } from "../features/vaults/VaultMenu";
import { Icon, IconButton, type IconName } from "./icons";
import { Row, SessionList } from "./LeftRows";
import { useStripMenu } from "./StripMenu";
import { HOSTS, KEYCHAIN } from "./Tabs";
import { useBarResize } from "./useBarResize";
import { keyOf } from "./shortcuts";

/** Collapsed width; the peek opens after resting this long on the icons. */
export const BAR_COLLAPSED = 48;
const PEEK_MS = 150;

export type BarProps = {
  active: string;
  onActivate: (id: string) => void;
  onNew?: () => void;
};

/**
 * Tabs on the left (board OwnerTabs): the vault row, Hosts and Keychain, the sessions, then New tab and the
 * collapse button at the bottom. The slot holds the column the terminal gives up; the bar sits in it, and while
 * peeking (collapsed + "Expand on hover") it is drawn wider over the terminal without resizing the slot.
 */
export function LeftBar({ active, onActivate, onNew }: Readonly<BarProps>) {
  const collapsed = useSettings((s) => s.barCollapsed);
  const hoverOn = useSettings((s) => s.expandOnHover);
  const { width, props: grip } = useBarResize();
  const [peek, setPeek] = useState(false);
  const timer = useRef<ReturnType<typeof setTimeout> | undefined>(undefined);
  useEffect(() => () => clearTimeout(timer.current), []);
  const peeking = peek && collapsed;
  const full = !collapsed || peeking;
  const strip = useStripMenu(onNew);
  const list = useRef<HTMLElement>(null);

  // Every visible tab row in the bar, top to bottom: arrows move between them (APG tabs, vertical), Home / End.
  function onKey(e: KeyboardEvent) {
    const rows = [...(list.current?.querySelectorAll<HTMLElement>('[role="tab"]') ?? [])];
    const i = rows.findIndex((x) => x === document.activeElement);
    const to = { ArrowDown: i + 1, ArrowUp: i - 1, Home: 0, End: rows.length - 1 }[e.key];
    if (to === undefined || i < 0) return;
    e.preventDefault();
    const row = rows[(to + rows.length) % rows.length];
    row?.focus();
    if (row?.dataset.tab) onActivate(row.dataset.tab);
  }

  return (
    <div className="lbar-slot" style={{ width: collapsed ? BAR_COLLAPSED : width }}>
      {/* oxlint-disable-next-line jsx-a11y/no-noninteractive-element-interactions -- the hover peek is a pointer convenience (each icon has its name and tooltip), and a right-click on the empty area is a shortcut for the palette's "Move tabs to the top" (A-09) */}
      <nav
        ref={list}
        className="lbar"
        aria-label="Session tabs"
        data-collapsed={!full || undefined}
        data-peek={peeking || undefined}
        style={{ width: full ? width : BAR_COLLAPSED }}
        onPointerEnter={() => {
          if (!collapsed || !hoverOn) return;
          clearTimeout(timer.current);
          timer.current = setTimeout(() => setPeek(true), PEEK_MS);
        }}
        onPointerLeave={() => {
          clearTimeout(timer.current);
          setPeek(false);
        }}
        onContextMenu={strip.onContextMenu}
        onKeyDown={onKey}
      >
        <VaultMenu className="lb-vault" />
        {/* oxlint-disable-next-line jsx-a11y/interactive-supports-focus -- roving tabindex: each tab is focusable, the tablist itself is not (APG tabs) */}
        <div role="tablist" aria-label="Tabs" aria-orientation="vertical" className="lb-fixed">
          <FixedRow id={HOSTS} label="Hosts" icon="home" active={active} onActivate={onActivate} />
          <FixedRow id={KEYCHAIN} label="Keychain" icon="key" active={active} onActivate={onActivate} />
        </div>
        <SessionList active={active} onActivate={onActivate} full={full} />
        <div className="lb-foot">
          <button type="button" className="lb-new" aria-label="New tab" title="New tab" onClick={onNew}>
            <Icon name="add" />
            <span className="lb-text">New tab</span>
          </button>
          <IconButton
            icon={collapsed ? "barExpand" : "barCollapse"}
            label={collapsed ? "Expand tabs" : "Collapse tabs"}
            shortcut={keyOf("Collapse or expand the tab bar")}
            className="lb-fold"
            onClick={() => {
              setPeek(false);
              setSetting({ barCollapsed: !collapsed });
            }}
          />
        </div>
        {!collapsed && <div className="lb-grip" {...grip} />}
      </nav>
      {strip.menu}
    </div>
  );
}

function FixedRow(p: { id: string; label: string; icon: IconName; active: string; onActivate: (id: string) => void }) {
  return (
    <Row id={p.id} label={p.label} active={p.active === p.id} onActivate={p.onActivate} className="lb-fixrow">
      <Icon name={p.icon} size={16} />
      <span className="lb-text lb-name">{p.label}</span>
    </Row>
  );
}
