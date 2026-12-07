import { useEffect, useState, type ReactNode } from "react";
import { Icon } from "../../app/icons";
import { LIFETIME_S, type Nearby, type NearbyView } from "./useNearby";
import "./nearby.css";
import { Callout } from "../../app/Callout";

/** What a screen's Nearby section says while it runs (M3Nearby 2a, 4a, 5). */
export type NearbyCopy = {
  looking: string;
  note?: string;
  /** Add device (2a): "· stops in 9:41". */
  countdown?: boolean;
  /** A requester that sees devices (Join, Pair this device). */
  ready?: string;
  delivered: string;
};

const BLOCKED =
  "Couldn't reach devices on this network — it may block discovery. Hopkeel keeps using your sync server.";
/** N1: a listener that stalls after our confirmation can't be told from a wrong code, so this never says "wrong". */
const NO_ACCEPT =
  "No nearby device accepted the code — check it, or wait: the request still goes through your sync server.";
/** A listener can't know whose code failed (a neighbour's try counts too), so its note is neutral and marks nothing. */
const TRIED_DEVICE = "A nearby device tried a different code. If it was yours, check the code on the new device.";
const TRIED_INVITE =
  "A nearby device tried a different code. If it was the person you invited, ask them to check their invite.";

/** "The Received over your network" chip (M3Nearby 2c, 3b, 4b). */
export function ReceivedChip() {
  return (
    <span className="v-chip nb-chip">
      <Icon name="network" size={14} />
      Received over your network
    </span>
  );
}

/**
 * The notice a nearby session that failed or met another code leaves (M3Nearby 6, 7): words, a shape and one text
 * button. `side`: an advertiser checked the code itself (`listen`, frame 7); a requester can't tell (`look`, N1).
 * `onEnterCode`: Add device, whose other code gets a neutral note with "Enter code again" (owner's ruling: the
 * listener can't know whose code failed).
 */
export function NearbyNotice({
  n,
  side,
  onEnterCode,
}: Readonly<{ n: Nearby; side: "listen" | "look"; onEnterCode?: () => void }>) {
  const v = n.view;
  if (v.s !== "blocked" && v.s !== "wrong") return null;
  const wrong = v.s === "wrong";
  // A listener (Add device, with a field to go back to; Invite): a neutral note, nothing marked wrong.
  if (wrong && side === "listen")
    return (
      <Callout as="div" icon="info" className="nb-notice" role="status">
        <span className="nb-notice-t">
          <span>{onEnterCode ? TRIED_DEVICE : TRIED_INVITE}</span>
          <button type="button" className="btn btn-sm" onClick={onEnterCode ?? n.retry}>
            {onEnterCode ? "Enter code again" : "Try again"}
          </button>
        </span>
      </Callout>
    );
  const text = wrong ? NO_ACCEPT : v.reason ? `${v.reason}. Hopkeel keeps using your sync server.` : BLOCKED;
  return (
    <Callout as="div" tone="warn" icon="alert" className="nb-notice" role="alert">
      <span className="nb-notice-t">
        <span>{text}</span>
        <button type="button" className="btn btn-sm" onClick={n.retry}>
          Try again
        </button>
      </span>
    </Callout>
  );
}

const clock = (s: number) => `${Math.floor(s / 60)}:${String(s % 60).padStart(2, "0")}`;

function Countdown({ since }: Readonly<{ since: number }>) {
  const [now, setNow] = useState(Date.now);
  useEffect(() => {
    const t = setInterval(() => setNow(Date.now()), 1000);
    return () => clearInterval(t);
  }, []);
  const left = Math.max(0, LIFETIME_S - Math.floor((now - since) / 1000));
  return <span className="dim nb-in"> · stops in {clock(left)}</span>;
}

function Row({ dot, title, note, act }: Readonly<{ dot: string; title: ReactNode; note?: string; act?: ReactNode }>) {
  return (
    <div className="nb-row">
      <span className="nb-mark">
        <span className={dot} aria-hidden="true" />
      </span>
      <div>
        <div className="nb-t">{title}</div>
        {note && <div className="dim small nb-n">{note}</div>}
      </div>
      {act}
    </div>
  );
}

const CHIP: Record<NearbyView["s"], string> = {
  off: "",
  starting: "",
  looking: "On this network",
  delivered: "On this network",
  stopped: "Off for now",
  blocked: "Off for now",
  wrong: "Closed",
  expired: "Closed",
};

/** A screen's Nearby section (M3Nearby): what the session is doing, with Stop while it runs. Nothing when off. */
export function NearbySection({ n, copy, side }: Readonly<{ n: Nearby; copy: NearbyCopy; side: "listen" | "look" }>) {
  const { view: v, focusAt, stop: onStop } = n;
  if (v.s === "off" || v.s === "starting") return null;
  const stop = (
    <button type="button" className="btn btn-sm" aria-label="Stop looking nearby" onClick={onStop}>
      Stop
    </button>
  );
  const notLooking = "Not looking. Requests still arrive through git.";
  const body =
    v.s === "looking" ? (
      v.peers > 0 && copy.ready ? (
        <Row dot="nb-sd nb-ok" title="A device nearby is ready" note={copy.ready} act={stop} />
      ) : (
        <Row
          dot="nb-spin"
          title={
            <>
              {copy.looking}
              {copy.countdown && <Countdown since={v.since} />}
            </>
          }
          note={copy.note}
          act={stop}
        />
      )
    ) : v.s === "delivered" ? (
      <Row dot="nb-sd nb-ok" title={copy.delivered} />
    ) : v.s === "wrong" && side === "listen" ? (
      <Row
        dot="nb-sd nb-off"
        title="Connection closed"
        note="Nothing was approved. Requests still arrive through git."
      />
    ) : v.s === "expired" ? (
      <Row dot="nb-sd nb-off" title="Stopped after 10 minutes" note="Requests still arrive through git." />
    ) : (
      <p className="dim small nb-plain">{notLooking}</p>
    );
  return (
    <section className="sec-card nb-sec" aria-label="Nearby" tabIndex={-1} ref={focusAt}>
      <div className="sec-head">
        <h3>Nearby</h3>
        <span className="v-chip">{CHIP[v.s]}</span>
      </div>
      {body}
    </section>
  );
}
