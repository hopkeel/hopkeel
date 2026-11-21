import { NearbyNotice } from "./NearbySection";
import type { Nearby } from "./useNearby";
import "./nearby.css";

/** Pair this device's one line under the code (M3Nearby 3a): it is also offering the code on the network, with Stop.
 * A failure or no device accepting it leaves the notice (N1) with Try again; nothing shows when off or stopped. */
export function NearbyOffer({ n }: Readonly<{ n: Nearby }>) {
  const v = n.view;
  if (v.s === "blocked" || v.s === "wrong") return <NearbyNotice n={n} side="look" />;
  if (v.s !== "looking" && v.s !== "delivered") return null;
  return (
    <div className="nb-offer" role="status">
      <span className="nb-sd nb-ok" aria-hidden="true" />
      {v.s === "looking" ? (
        <>
          <span>Also offering this code on your network</span>
          <button type="button" className="btn btn-sm" onClick={n.stop}>
            Stop
          </button>
        </>
      ) : (
        <span>Request delivered over your network</span>
      )}
    </div>
  );
}
