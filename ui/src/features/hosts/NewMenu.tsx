import { Icon } from "../../app/icons";
import { ItemMenu, useItemMenu } from "../../app/ItemMenu";
import { keyOf } from "../../app/shortcuts";
import { requestEditor } from "../../state/ui";
import { openJoin } from "../vaults/join/JoinVault";
import { MENU_ICON } from "../../app/menuIcons";

/** Hosts › + New… (M3Invite 3a): a host in the folder open here, or a team vault to add or join. */
export function NewMenu({
  folder,
  vaultId,
  block,
}: Readonly<{ folder: string[]; vaultId: string | null; block: string | null }>) {
  const m = useItemMenu();
  return (
    <ItemMenu
      m={m}
      label="New…"
      title="New host or team vault"
      triggerClass="btn btn-sm btn-primary"
      align="end"
      trigger={
        <>
          <Icon name="add" />
          New…
        </>
      }
      items={[
        {
          id: "host",
          label: "New host",
          icon: MENU_ICON.add,
          kbd: keyOf("New host"),
          disabled: block ?? undefined,
          onClick: () => requestEditor({ kind: "host", id: null, folder, vaultId }),
        },
        {
          id: "add",
          label: "Add team vault…",
          icon: MENU_ICON.add,
          sep: true,
          onClick: () => requestEditor({ kind: "vault", mode: "clone" }),
        },
        { id: "join", label: "Join team vault…", icon: MENU_ICON.join, onClick: () => openJoin() },
      ]}
    />
  );
}
