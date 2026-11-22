import { Menu } from "@base-ui/react/menu";
import { useState, type ReactNode } from "react";
import { useShallow } from "zustand/shallow";
import { OsGlyph, OsMark } from "../features/os/OsGlyph";
import { PERSONAL_COLOUR, vaultInk } from "../features/vaults/colours";
import { useOpenVaultId } from "../features/vaults/VaultMenu";
import { useHosts } from "../state/hosts";
import { useSessions } from "../state/sessions";
import { setSetting, tabOrder, useSettings } from "../state/tabs";
import { Icon, IconButton } from "./icons";
import { CLOSE_KEY } from "./platform";
import { useMenu, viaBackdrop } from "./menus";
import { MARK_LABEL, rowMark, statusWords, type Mark } from "./sessionMarks";
import { STATUS_LABEL } from "./tabInfo";
import { progressFill, useSessionView } from "./tabView";
import { useRowCard } from "./RouteCard";
import { percentWords, type ProgressState } from "../features/session/finished";
import { isPickClick, togglePick } from "../features/split/split";
import { PickNum, pickHandlers, useSplitFace, type SplitFace } from "../features/split/pickFace";

/** What a session row does besides selecting: close (×, middle-click) and its tab menu (right-click, the keys). */
export type RowActs = { onClose: (id: string) => void; onMenu: (id: string, byKey?: boolean) => void };
type ListProps = { active: string; onActivate: (id: string) => void; full: boolean; acts: RowActs };

/** Each tab's vault (its first session's saved host; local and quick sessions are the personal vault's). */
function useTabVaults(ids: readonly string[]) {
  const hostIds = useSessions(
    useShallow((s) =>
      ids.map((id) => (s.sessions[id] ?? Object.values(s.sessions).find((x) => x.tab === id))?.target.hostId ?? null),
    ),
  );
  const hosts = useHosts((s) => s.hosts);
  const vaults = useHosts((s) => s.vaults);
  const personal = useHosts((s) => s.vault?.id ?? "");
  // A vault not in the list (never a team's) is the personal one, so no session drops out of the groups.
  return hostIds.map((h) => {
    const v = h ? hosts.find((x) => x.id === h)?.vault_id : undefined;
    return v && vaults.some((x) => x.id === v) ? v : personal;
  });
}

/** The "Sessions" heading with its options, then the session rows: in opening order, or grouped by vault (the open
 * vault first, then the rest in vault order), each group foldable under a heading in its colour. */
export function SessionList({ active, onActivate, full, acts }: Readonly<ListProps>) {
  const ids = useSessions(useShallow((s) => tabOrder(s.sessions)));
  const group = useSettings((s) => s.groupByVault);
  const vaultOf = useTabVaults(ids);
  const vaults = useHosts((s) => s.vaults);
  const colours = useSettings((s) => s.vaultColours);
  const open = useOpenVaultId();
  const [folded, setFolded] = useState<ReadonlySet<string>>(new Set());
  // The rows' hover card while they show their text; the collapsed bar keeps each row's tooltip.
  const card = useRowCard();
  const rows = (xs: readonly string[]) =>
    xs.map((id) => (
      <SessionRow
        key={id}
        id={id}
        active={active === id}
        onActivate={onActivate}
        full={full}
        acts={{ ...acts, onMenu: (x, byKey) => (card.hide(), acts.onMenu(x, byKey)) }}
        card={full ? card : undefined}
      />
    ));
  const order = [...vaults].sort((a, b) => Number(b.id === open) - Number(a.id === open));
  return (
    <div className="lb-sessions">
      <div className="lb-head">
        <span className="lb-text">Sessions</span>
        <SessionOptions />
      </div>
      {!group || !vaults.length ? (
        // oxlint-disable-next-line jsx-a11y/interactive-supports-focus -- roving tabindex across the bar (LeftBar's onKey)
        <div role="tablist" aria-label="Sessions" aria-orientation="vertical">
          {rows(ids)}
        </div>
      ) : (
        order.map((v) => {
          const mine = ids.filter((_, i) => vaultOf[i] === v.id);
          if (!mine.length) return null;
          const shut = folded.has(v.id);
          return (
            <div key={v.id} className="lb-group">
              <button
                type="button"
                className="lb-ghead vault-ink"
                aria-expanded={!shut}
                // Collapsed, the heading shows only its chevron: the name stays its label and tooltip (review F5).
                aria-label={v.name}
                title={v.name}
                aria-controls={`lb-g-${v.id}`}
                style={vaultInk(colours[v.id] ?? PERSONAL_COLOUR)}
                onClick={() =>
                  setFolded((f) => {
                    const n = new Set(f);
                    if (!n.delete(v.id)) n.add(v.id);
                    return n;
                  })
                }
              >
                <span className="lb-text">{v.name}</span>
                <Icon name={shut ? "chevron" : "chevronDown"} />
              </button>
              {/* oxlint-disable-next-line jsx-a11y/interactive-supports-focus -- roving tabindex across the bar (LeftBar's onKey) */}
              <div
                role="tablist"
                id={`lb-g-${v.id}`}
                aria-label={`${v.name} sessions`}
                aria-orientation="vertical"
                hidden={shut}
              >
                {rows(mine)}
              </div>
            </div>
          );
        })
      )}
      {full && card.card}
    </div>
  );
}

/** A session row. Full: the OS icon in its vault's colour, the name, "<vault>, <status>", and a mark only when it
 * needs a look. Collapsed: the icon with every state (A-07 badge), or the mark when there is one. */
function SessionRow({
  id,
  active,
  onActivate,
  full,
  acts,
  card,
}: {
  id: string;
  active: boolean;
  onActivate: (id: string) => void;
  full: boolean;
  acts: RowActs;
  card?: ReturnType<typeof useRowCard>;
}) {
  const v = useSessionView(id, active);
  const split = useSplitFace(id);
  if (!v) return null;
  const mark = rowMark(v, !!v.done);
  const words = statusWords(v);
  // Task 21: a running command's progress takes the second line's status words.
  const sub =
    v.percent != null ? percentWords(v.percent, v.progress ?? "normal") : v.elapsed ? `running ${v.elapsed}` : words;
  const name = [
    v.name,
    mark && MARK_LABEL[mark].toLowerCase(),
    split.picked && `picked ${split.picked}`,
    split.lit && "in split view",
  ]
    .filter(Boolean)
    .join(", ");
  return (
    <Row
      id={id}
      label={name}
      active={active}
      onActivate={onActivate}
      className="lb-srow"
      split={split}
      percent={v.percent}
      progress={v.progress}
      peek={card && { describedBy: card.describedBy(id), show: (el) => card.show(id, el), hide: card.hide }}
      onAux={() => !v.pinned && acts.onClose(id)}
      onMenu={() => acts.onMenu(id)}
      close={
        v.pinned ? undefined : (
          <IconButton
            icon="close"
            label={`Close ${v.label}`}
            shortcut={CLOSE_KEY}
            className="lb-x"
            onClick={() => acts.onClose(id)}
          />
        )
      }
    >
      {full ? (
        <span className="lb-os vault-ink" style={vaultInk(v.colour)} aria-hidden="true">
          <OsGlyph glyph={v.glyph} />
        </span>
      ) : v.osText ? (
        <OsMark glyph={v.glyph} label={`${v.osText}, ${words}`} state={v.status} colour={v.colour} />
      ) : (
        <span className="dot" role="img" aria-label={STATUS_LABEL[v.status]} data-state={v.status} />
      )}
      <span className="lb-text lb-two">
        <span className="lb-name">
          {v.label}
          {v.env && (
            <span className="env" data-env={v.env}>
              {v.env}
            </span>
          )}
          {v.saving && <span className="tab-sv">Saving</span>}
        </span>
        <span className="lb-sub">
          {v.vaultShort}, {sub}
        </span>
      </span>
      {split.picked > 0 && <PickNum n={split.picked} colour={v.colour} />}
      {mark && <MarkIcon mark={mark} />}
    </Row>
  );
}

/** The marks differ by shape, not only colour (A-07): ◆ needs you, ○ dropped, ✓ finished and not seen. */
function MarkIcon({ mark }: { mark: Exclude<Mark, null> }) {
  return (
    <span className="lb-mark" data-mark={mark} role="img" aria-label={MARK_LABEL[mark]}>
      {mark === "done" && <Icon name="check" />}
    </span>
  );
}

/** The "Sessions" heading's ⋯: Group by vault and Expand on hover, as checkbox items. */
function SessionOptions() {
  const group = useSettings((s) => s.groupByVault);
  const hover = useSettings((s) => s.expandOnHover);
  const { root, finalFocus } = useMenu();
  return (
    <Menu.Root {...root}>
      <Menu.Trigger className="ibtn lb-opts" aria-label="Session options" title="Group by vault, expand on hover">
        <Icon name="more" />
      </Menu.Trigger>
      <Menu.Portal>
        <Menu.Positioner className="menu-pos" side="bottom" align="end" sideOffset={4} collisionPadding={4}>
          <Menu.Popup className="menu" finalFocus={finalFocus}>
            <Menu.CheckboxItem
              className="menu-item lb-check"
              checked={group}
              onCheckedChange={(on: boolean) => setSetting({ groupByVault: on })}
            >
              <span className="vm-check" aria-hidden="true">
                <Menu.CheckboxItemIndicator>
                  <Icon name="check" />
                </Menu.CheckboxItemIndicator>
              </span>
              Group by vault
            </Menu.CheckboxItem>
            <Menu.CheckboxItem
              className="menu-item lb-check"
              checked={hover}
              onCheckedChange={(on: boolean) => setSetting({ expandOnHover: on })}
            >
              <span className="vm-check" aria-hidden="true">
                <Menu.CheckboxItemIndicator>
                  <Icon name="check" />
                </Menu.CheckboxItemIndicator>
              </span>
              Expand on hover
            </Menu.CheckboxItem>
          </Menu.Popup>
        </Menu.Positioner>
      </Menu.Portal>
    </Menu.Root>
  );
}

/** One tab row: the button carries the name (rows hide their text when collapsed) and controls its panel. */
export function Row(p: {
  id: string;
  label: string;
  active: boolean;
  onActivate: (id: string) => void;
  className: string;
  children: ReactNode;
  /** Session rows: middle-click closes, right-click opens the tab menu, and the × beside the row. */
  onAux?: () => void;
  onMenu?: () => void;
  close?: ReactNode;
  /** Session rows: picked to split the screen (Ctrl/⌘-click, Ctrl/⌘+Space), lit while in the view on screen. */
  split?: SplitFace;
  /** Session rows: the percent a running command reports, as a fill behind the row. */
  percent?: number | null;
  progress?: ProgressState;
  /** Full session rows: the hover card (on hover and keyboard focus) in place of the tooltip. */
  peek?: { describedBy: string | undefined; show: (el: Element) => void; hide: () => void };
}) {
  const split = p.split;
  const peek = p.peek;
  return (
    <span
      className="lb-wrap"
      data-lit={split?.lit || undefined}
      data-prog={p.percent != null ? (p.progress ?? "normal") : undefined}
      style={progressFill(p.percent)}
    >
      <button
        type="button"
        role="tab"
        id={`tab-${p.id}`}
        data-tab={p.id}
        aria-selected={p.active}
        aria-controls={`panel-${p.id}`}
        aria-label={p.label}
        title={peek ? undefined : p.label}
        aria-describedby={peek?.describedBy}
        onMouseEnter={peek && ((e) => peek.show(e.currentTarget))}
        onMouseLeave={peek?.hide}
        onFocus={peek && ((e) => peek.show(e.currentTarget))}
        onBlur={peek?.hide}
        tabIndex={p.active ? 0 : -1}
        className={`lb-row ${p.className}`}
        data-active={p.active || undefined}
        {...(split && pickHandlers(p.id))}
        onClick={(e) => (split && isPickClick(e) ? togglePick(p.id) : p.onActivate(p.id))}
        onAuxClick={(e) => {
          if (e.button === 1) p.onAux?.();
        }}
        onContextMenu={(e) => {
          if (viaBackdrop(e)) return;
          // Hosts and Keychain have no menu, nor the browser's.
          e.preventDefault();
          p.onMenu?.();
        }}
      >
        {p.children}
      </button>
      {p.close}
    </span>
  );
}
