import { Menu } from "@base-ui/react/menu";
import type { VaultSummaryDto } from "../../bindings";
import { Icon } from "../../app/icons";
import { MenuIcon } from "../../app/ItemMenu";
import { MENU_ICON } from "../../app/menuIcons";
import { useMenu } from "../../app/menus";
import { useHosts } from "../../state/hosts";
import { useSettings } from "../../state/tabs";
import { requestEditor } from "../../state/ui";
import { PERSONAL_COLOUR, useVaultLook, vaultInk } from "./colours";
import { openJoin } from "./join/JoinVault";
import { openSyncCenter } from "./center/store";
import { showVault } from "./store";
import { syncText } from "./syncText";

/** A vault's state in a word or two, for the vault menu (board OwnerVaultTab A). */
export const stateWords = (v: VaultSummaryDto) =>
  v.joining === "waiting"
    ? "Waiting for approval"
    : LOUD.has(v.state.type)
      ? syncText(v.state).label
      : v.attention?.type === "SignIn" || v.helper_sign_in
        ? "Sign in to sync"
        : v.ready_to_send > 0
          ? `${v.ready_to_send} to send`
          : syncText(v.state).label;
/** States that need a look: they win over "Sign in to sync" and "N to send" in the vault menu (owner R2). */
const LOUD: ReadonlySet<VaultSummaryDto["state"]["type"]> = new Set([
  "Conflicts",
  "WaitingForReview",
  "ChangesRefused",
  "LocalChangesRefused",
  "HistoryRewritten",
  "PushFailed",
]);

/** The open vault's id: the vault tab's team vault, else the personal vault. */
export const useOpenVaultId = () => useHosts((s) => s.navVault ?? s.vault?.id ?? null);

/**
 * The vault tab (top) or the vault row (left bar): the open vault's colour dot and name; it opens the vault menu, which
 * lists every vault with its state and switches the one in view, then Add and Join.
 */
export function VaultMenu({ className }: Readonly<{ className: string }>) {
  const vaults = useHosts((s) => s.vaults);
  const colours = useSettings((s) => s.vaultColours);
  const open = useOpenVaultId();
  const look = useVaultLook(open);
  const { root, finalFocus } = useMenu();
  return (
    <Menu.Root {...root}>
      {/* The name is the tooltip too: below 1100 px the tab shows only the dot (owner R1 review F8). */}
      <Menu.Trigger
        className={className}
        data-tour="vault"
        aria-label={`${look.name}, switch vault`}
        title={`${look.name}, switch vault`}
      >
        <span className="vdot" style={vaultInk(look.colour)} aria-hidden="true" />
        <span className="vault-name">{look.name}</span>
        <Icon name="chevronDown" />
      </Menu.Trigger>
      <Menu.Portal>
        <Menu.Positioner className="menu-pos" side="bottom" align="start" sideOffset={4} collisionPadding={4}>
          <Menu.Popup className="menu vault-menu" finalFocus={finalFocus}>
            <Menu.RadioGroup value={open ?? ""} onValueChange={(id: unknown) => showVault(String(id))}>
              {vaults.map((v) => (
                <Menu.RadioItem key={v.id} value={v.id} closeOnClick className="menu-item vm-item">
                  <span className="vm-check" aria-hidden="true">
                    <Menu.RadioItemIndicator>
                      <Icon name="check" />
                    </Menu.RadioItemIndicator>
                  </span>
                  <span className="vdot" style={vaultInk(colours[v.id] ?? PERSONAL_COLOUR)} aria-hidden="true" />
                  <span className="vm-name">{v.name}</span>
                  <span className="vm-state">{stateWords(v)}</span>
                </Menu.RadioItem>
              ))}
            </Menu.RadioGroup>
            <Menu.Separator className="menu-sep" />
            <Menu.Item className="menu-item" onClick={() => openSyncCenter(open ?? undefined)}>
              <MenuIcon name={MENU_ICON.sync} />
              Sync center
            </Menu.Item>
            <Menu.Item className="menu-item" onClick={() => requestEditor({ kind: "vault", mode: "clone" })}>
              <MenuIcon name={MENU_ICON.add} />
              Add team vault…
            </Menu.Item>
            <Menu.Item className="menu-item" onClick={() => openJoin()}>
              <MenuIcon name={MENU_ICON.join} />
              Join team vault…
            </Menu.Item>
          </Menu.Popup>
        </Menu.Positioner>
      </Menu.Portal>
    </Menu.Root>
  );
}
