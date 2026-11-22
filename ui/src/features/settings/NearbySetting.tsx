import { useState } from "react";
import { commands } from "../../bindings";
import { errText } from "../../state/hosts";
import { setNearbySetting, useNearbySetting } from "../nearby/useNearby";

/** Settings › Devices › Pairing and invites (M3Nearby 1): "Find nearby devices while pairing or inviting", off by
 * default and kept on this device. The state is text beside the switch as well as its position. */
export function NearbySetting() {
  const on = useNearbySetting();
  const [err, setErr] = useState<string | null>(null);
  async function flip() {
    if (on === null) return;
    const want = !on;
    setErr(null);
    // Off at once (nothing may keep running); on only once it is saved.
    if (!want) setNearbySetting(false);
    try {
      await commands.putNearbySetting(want);
      if (want) setNearbySetting(true);
    } catch (e) {
      setNearbySetting(!want);
      setErr(errText(e));
    }
  }
  return (
    <section aria-labelledby="dv-nb" className="dv-nb">
      <h3 id="dv-nb">Pairing and invites</h3>
      <div className="set-row">
        <div className="set-text">
          <span className="set-label" id="dv-nb-l">
            Find nearby devices while pairing or inviting
          </span>
          <span className="set-note">
            Hopkeel looks for your other computers on the same network only while a pairing or invite screen is open.
            Your network may ask to allow it.
          </span>
        </div>
        <span className="dv-nb-sw">
          <span className="dim small">{on ? "On" : "Off"}</span>
          <button
            type="button"
            className="set-switch"
            role="switch"
            aria-checked={on ?? false}
            aria-labelledby="dv-nb-l"
            disabled={on === null}
            onClick={() => void flip()}
          />
        </span>
      </div>
      {err && (
        <p role="alert" className="err small">
          Couldn't save the setting: {err}
        </p>
      )}
      <span className="set-note">Off by default. Your sync server is always used, with or without this.</span>
    </section>
  );
}
