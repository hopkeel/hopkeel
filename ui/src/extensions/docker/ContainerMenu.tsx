import { useState } from "react";
import { copyText } from "../../app/clipboard";
import { ItemMenu, useItemMenu, type ItemMenuState, type MenuItem } from "../../app/ItemMenu";
import { Confirm } from "../../features/hosts/common";
import type { Container } from "./parse";
import type { DockerCtx } from "./ui";
import { MENU_ICON } from "../../app/menuIcons";

/**
 * A container's actions (Start or Stop…, Pause or Unpause, Copy container ID, Remove container…) and their confirms:
 * the details' ⋯ (`label`) and the container row's right-click (`m`, the row's) render this same list (A-09).
 */
export function ContainerMenu({ c, d, m, label }: { c: Container; d: DockerCtx; m?: ItemMenuState; label?: string }) {
  const own = useItemMenu();
  const [ask, setAsk] = useState<"stop" | "rm" | null>(null);
  const act = (a: string) => d.act("container_action", [a, c.id]);
  const items: MenuItem[] = [
    c.running
      ? { id: "stop", label: "Stop…", icon: MENU_ICON.stop, onClick: () => setAsk("stop") }
      : { id: "start", label: "Start", icon: MENU_ICON.start, onClick: () => act("start") },
    c.state === "paused"
      ? { id: "unpause", label: "Unpause", icon: MENU_ICON.resume, onClick: () => act("unpause") }
      : {
          id: "pause",
          label: "Pause",
          icon: MENU_ICON.pause,
          disabled: c.running ? undefined : "The container is not running.",
          onClick: () => act("pause"),
        },
    {
      id: "copy",
      label: "Copy container ID",
      icon: MENU_ICON.copy,
      onClick: () => void copyText(c.id).catch(() => d.say("Copy failed")),
    },
    {
      id: "rm",
      label: "Remove container…",
      icon: MENU_ICON.delete,
      danger: true,
      sep: true,
      onClick: () => setAsk("rm"),
    },
  ];
  return (
    <>
      <ItemMenu
        m={m ?? own}
        items={items}
        label={label}
        menuLabel={`Actions for ${c.name}`}
        variant="card"
        triggerClass="ibtn dk-ib"
        popupClass="dk-menu"
        itemClass="dk-mi"
      />
      {ask && (
        <Confirm
          title={`${ask === "rm" ? "Remove" : "Stop"} ${c.name}?`}
          body={
            ask === "rm"
              ? "Removes the container and its writable layer. Its volumes stay."
              : "The container stops. Start it again from this menu."
          }
          action={ask === "rm" ? "Remove" : "Stop"}
          onConfirm={() => d.run("container_action", [ask, c.id])}
          onClose={() => setAsk(null)}
        />
      )}
    </>
  );
}
