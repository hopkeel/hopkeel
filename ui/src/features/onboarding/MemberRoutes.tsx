import { useState, type ReactNode } from "react";
import { useUi } from "../../state/ui";
import { Confirm } from "../hosts/common";
import { RouteIcon, type RouteGlyph } from "./RouteIcons";
import "./firstrun.css";

/** Settings › General › Danger zone, with Reset this computer in view. */
export function goToReset() {
  useUi.setState({ settingsFocus: "reset" });
  useUi.getState().openTool("tool:settings");
}

/** A route that holds its own button (FirstRunNotMember's rows). */
function Route({
  icon,
  title,
  children,
  action,
  onAction,
}: Readonly<{ icon: RouteGlyph; title: string; children: ReactNode; action: string; onAction: () => void }>) {
  return (
    <div className="fr-choice fr-route fr-static">
      <RouteIcon name={icon} />
      <span>
        <b>{title}</b>
        <span className="fr-s">{children}</span>
      </span>
      <button type="button" className="btn btn-sm" onClick={onAction}>
        {action}
      </button>
    </div>
  );
}

/** The two ways into a team vault this computer isn't a member of (FirstRunNotMember, FirstRunVaultFound): pair with a
 * device that is, or ask with an invite code. This computer is already set up, so pairing means starting it again:
 * the button says so and leads to Reset this computer (coordinator ruling). */
export function MemberRoutes({
  pairText,
  inviteText,
  onInvite,
}: Readonly<{ pairText: string; inviteText: string; onInvite: () => void }>) {
  const [asking, setAsking] = useState(false);
  return (
    <div className="fr-choices">
      <Route
        icon="devices"
        title="I'm a member on another device"
        action="Pair this computer"
        onAction={() => setAsking(true)}
      >
        {pairText}
      </Route>
      <Route icon="mail" title="An admin sent me an invite code" action="Use invite code" onAction={onInvite}>
        {inviteText}
      </Route>
      {asking && (
        <Confirm
          title="Pair this computer"
          tone="primary"
          body="Pairing replaces this computer's setup: it joins your Hopkeel as one of your devices, and your vaults come across from the other one. Reset this computer first, then choose “I already use Hopkeel”. A reset is kept for 7 days, so you can undo it."
          action="Go to Reset this computer"
          onConfirm={async () => {
            goToReset();
            return null;
          }}
          onClose={() => setAsking(false)}
        />
      )}
    </div>
  );
}
