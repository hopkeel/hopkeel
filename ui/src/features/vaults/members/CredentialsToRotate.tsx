import { useEffect, useState } from "react";
import { ItemMenu, useItemMenu } from "../../../app/ItemMenu";
import { refItems, useEditScope } from "../../../app/editTargets";
import { commands, type RotationItemDto, type RotationListDto, type VaultSummaryDto } from "../../../bindings";
import { errText } from "../../../state/hosts";
import { BlockedHint } from "../../hosts/common";
import { bumpMembers, useMembersRev } from "./Members";
import { RotateFromList } from "./RotateFromList";
import { doneText, kindText, leftText } from "./rotationText";

/** Team vault `vault`'s lists with something left, reloaded after a round and after a change here; null while the
 * first load runs. */
export function useRotationLists(vault: Readonly<VaultSummaryDto>) {
  const rev = useMembersRev((s) => s.rev);
  const [lists, setLists] = useState<readonly RotationListDto[] | null>(null);
  const [err, setErr] = useState<string | null>(null);
  const stamp = `${rev}:${JSON.stringify(vault.state)}`;
  useEffect(() => {
    let live = true;
    commands.rotationLists(vault.id).then(
      (l) => live && (setLists(l), setErr(null)),
      (e: unknown) => live && setErr(errText(e)),
    );
    return () => {
      live = false;
    };
    // oxlint-disable-next-line react/exhaustive-effect-dependencies -- stamp is the trigger: reload after a round or a change here
  }, [vault.id, stamp]);
  return { lists, err };
}

/** Members & access › Credentials to rotate (M3Rotation): after someone leaves, what they could read, until each is
 * changed. Keys rotate from here; anything else is changed on the server, saved here, then marked. */
export function CredentialsToRotate({ vault }: Readonly<{ vault: VaultSummaryDto }>) {
  const { lists, err } = useRotationLists(vault);
  const [rotating, setRotating] = useState<{ list: RotationListDto; item: RotationItemDto } | null>(null);
  if (err)
    return (
      <p role="alert" className="err">
        {err}
      </p>
    );
  if (!lists?.length) return null;
  return (
    <>
      {lists.map((l) => (
        <RotationList key={l.removal} vault={vault} list={l} onRotate={(item) => setRotating({ list: l, item })} />
      ))}
      {rotating && (
        <RotateFromList
          vault={vault}
          list={rotating.list}
          item={rotating.item}
          onClose={() => {
            setRotating(null);
            bumpMembers();
          }}
        />
      )}
    </>
  );
}

function RotationList({
  vault,
  list,
  onRotate,
}: Readonly<{ vault: VaultSummaryDto; list: RotationListDto; onRotate: (i: RotationItemDto) => void }>) {
  const head = `rot-${list.removal}`;
  // The "change it on the server" line once, on the first credential marked by hand (as the board shows it).
  const firstMark = list.items.find((i) => !i.done && !i.key_id)?.secret;
  return (
    <section className="m-rot" aria-labelledby={head}>
      <h3 className="m-rot-h" id={head}>
        Credentials to rotate <span className="m-rot-left">{list.left} left</span>
      </h3>
      <p className="m-rot-intro">
        {leftText(list)}. {list.device ? "It" : "They"} can still read these from the vault's history, so change them.
        Any member can rotate a key or mark a password changed.
      </p>
      <ul className="m-rot-l">
        {list.items.map((i) => (
          <Item
            key={i.secret}
            vault={vault}
            removal={list.removal}
            item={i}
            hint={i.secret === firstMark}
            onRotate={() => onRotate(i)}
          />
        ))}
      </ul>
    </section>
  );
}

function Item({
  vault,
  removal,
  item,
  hint,
  onRotate,
}: Readonly<{ vault: VaultSummaryDto; removal: string; item: RotationItemDto; hint: boolean; onRotate: () => void }>) {
  const [busy, setBusy] = useState(false);
  const [now] = useState(Date.now);
  // Where it lives, while it still exists: "Change it on the server, then save the new one here" (owner, 2026-12-05).
  const menu = useItemMenu();
  useEditScope();
  const edits = item.done ? [] : refItems(item.place ? [item.place] : [], vault.id);
  const [err, setErr] = useState<string | null>(null);
  const why = `rot-why-${removal}-${item.secret}`;
  const mark = async () => {
    setBusy(true);
    try {
      await commands.markRotated(vault.id, removal, item.secret);
      bumpMembers();
    } catch (e) {
      setErr(errText(e));
    } finally {
      setBusy(false);
    }
  };
  const note = item.done
    ? doneText(item, now)
    : item.key_id
      ? item.replaced
        ? `The new key is on the ${item.hosts === 1 ? "host" : `${item.hosts} hosts`}. Remove the old one soon.`
        : `Adds a new key to the ${item.hosts === 1 ? "host" : `${item.hosts} hosts`}, shares it, then removes the old one.`
      : hint
        ? "Change it on the server, then save the new one here."
        : null;
  return (
    // oxlint-disable-next-line jsx-a11y/no-noninteractive-element-interactions -- the right-click is a pointer shortcut for the row's ⋯ menu, which is a button
    <li
      className="m-rot-r"
      data-done={item.done || undefined}
      onContextMenu={edits.length ? menu.onContextMenu() : undefined}
    >
      <span className="m-rot-n">
        <b>{item.label}</b>
        <span>{kindText(item)}</span>
        {note && <em>{note}</em>}
        <BlockedHint id={why} reason={item.done ? null : item.blocked} />
        {err && (
          <span role="alert" className="err small">
            {err}
          </span>
        )}
      </span>
      {!item.done &&
        (item.key_id ? (
          <button
            type="button"
            className="m-rot-act"
            disabled={!!item.blocked}
            aria-describedby={item.blocked ? why : undefined}
            aria-label={`Rotate ${item.label} now`}
            onClick={onRotate}
          >
            Rotate now
          </button>
        ) : (
          <button
            type="button"
            className="m-rot-act quiet"
            disabled={busy || !!item.blocked}
            aria-describedby={item.blocked ? why : undefined}
            aria-label={`Mark ${item.label} changed`}
            onClick={() => void mark()}
          >
            Mark changed
          </button>
        ))}
      {edits.length > 0 && <ItemMenu m={menu} items={edits} label={`More actions for ${item.label}`} />}
    </li>
  );
}
