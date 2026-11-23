import type { Ref } from "react";
import type { VaultSummaryDto } from "../../../bindings";
import { useHosts } from "../../../state/hosts";
import { openResolve } from "../conflicts/store";
import { openVault } from "../store";
import { runSyncNow, useNow, useSync } from "../sync";
import { useSyncSettings } from "../syncSettings";
import { agoText } from "../syncRow";
import { canSync } from "../vaultActions";
import { useSyncCenter } from "./store";
import { actionOf, needs, problemOf, stateLine, stateWord } from "./words";

/** One vault: name, its state in a line, a state word, and the one action it needs (nothing when it's fine). */
function VaultRow({ v, now }: Readonly<{ v: VaultSummaryDto; now: number }>) {
  const lastAt = useSync((s) => s.lastAt[v.id]);
  const a = actionOf(v);
  const loud = needs(v) > 0 || problemOf(v) !== null;
  const line = stateLine(v);
  const go = () => {
    if (a?.to === "resolve") void openResolve(v.id);
    else if (a?.to === "settings") openVault(v.id, "settings");
    else useSyncCenter.setState({ view: v.id });
  };
  return (
    <li className="sc-ar">
      <span className="sc-text">
        <b>{v.name}</b>
        <span>{!loud && lastAt && v.remote ? `${line} · synced ${agoText(lastAt, now)}` : line}</span>
      </span>
      <span className="sc-ars" data-loud={loud || undefined}>
        {stateWord(v)}
      </span>
      <span className="sc-arb">
        {a && (
          <button type="button" className="btn btn-sm" aria-label={`${a.label} ${v.name}`} onClick={go}>
            {a.label}
          </button>
        )}
      </span>
    </li>
  );
}

const every = (min: number) => (min === 1 ? "every minute" : `every ${min} minutes`);

/** All vaults: what waits to go out, what came in, and how each vault stands with its server. */
export function AllVaults({ heading }: Readonly<{ heading: Ref<HTMLHeadingElement> }>) {
  const vaults = useHosts((s) => s.vaults);
  const interval = useSyncSettings((s) => s.interval_min);
  const now = useNow();
  const syncable = vaults.filter(canSync);
  // True only when every vault with a server asks before sending (owner call, round 1; a personal vault never asks):
  // otherwise most changes go out on their own.
  const synced = vaults.filter((v) => v.remote);
  const holdAll = synced.length > 0 && synced.every((v) => v.ask_before_sending);
  return (
    <>
      <h1 ref={heading} tabIndex={-1}>
        All vaults
      </h1>
      <p className="sc-lead">
        What waits to go out, what came in, and how each vault stands with its server.{" "}
        {holdAll
          ? "Nothing leaves this device until you send it."
          : "Changes go out on their own. What came in waits here for you."}
      </p>
      <ul className="sc-arl" aria-label="Vaults">
        {vaults.map((v) => (
          <VaultRow key={v.id} v={v} now={now} />
        ))}
      </ul>
      <div className="sc-foot">
        <button
          type="button"
          className="btn btn-sm"
          disabled={!syncable.length}
          onClick={() => syncable.forEach((v) => void runSyncNow(v.id))}
        >
          Sync all now
        </button>
        <span className="sc-hint">Hopkeel also syncs on its own {every(interval)}.</span>
      </div>
    </>
  );
}
