import { listen } from "@tauri-apps/api/event";
import { useEffect, useState } from "react";
import { LINK_EVENT, commands, type DeepLinkDto } from "../../bindings";
import { Icon, IconButton } from "../../app/icons";
import { useSessions } from "../../state/sessions";
import { Confirm } from "../hosts/common";
import { openJoin } from "../vaults/join/JoinVault";
import "./links.css";

type Connect = Extract<DeepLinkDto, { type: "Connect" }>;
type Note = { title: string; detail: string };
const NO_HOST = "No host with this link in your vaults";

/** What a notice says for a link that opens nothing. */
function noteOf(message: string): Note {
  if (message === NO_HOST)
    return { title: NO_HOST, detail: "Ask whoever sent it which vault it is in, or check Hosts." };
  return { title: "This link was refused", detail: message };
}

/**
 * `hopkeel://` links (M3-R22, M3Invite 5, 5b). Rust parses and keeps the latest link; this takes it when the window is
 * ready (mounted after unlock, so a link that came while locked or at a cold start is taken now) and again on each
 * `LINK_EVENT`. A join link opens Join team vault prefilled; a connect link asks first and nothing dials before
 * Connect; anything else is a notice. A newer link replaces the confirm on screen.
 */
export function LinkHost() {
  const [connect, setConnect] = useState<Connect | null>(null);
  const [note, setNote] = useState<Note | null>(null);
  useEffect(() => {
    const show = (l: DeepLinkDto | null) => {
      if (!l) return;
      switch (l.type) {
        case "Join":
          // One modal at a time: a join link replaces a connect confirm.
          setConnect(null);
          return openJoin({ text: l.invite });
        case "Connect":
          setNote(null);
          return setConnect(l);
        case "Pair":
          // Pairing starts on the new computer's start screen; here it only explains (nothing is cloned).
          return setNote({
            title: "This computer is already set up",
            detail: "Open the pair link on the new computer. To approve it here, use Settings › Devices › Add device.",
          });
        case "Notice":
          setConnect(null);
          return setNote(noteOf(l.message));
      }
    };
    const take = () => void commands.pendingDeepLink().then(show, () => {});
    take();
    const un = listen<unknown>(LINK_EVENT, take).catch(() => null);
    return () => void un.then((f) => f?.());
  }, []);
  return (
    <>
      {connect && (
        <Confirm
          key={`${connect.vault_id}/${connect.host_id}`}
          title={`Open a session to ${connect.label} in ${connect.vault}?`}
          tone="primary"
          action="Connect"
          body={
            <>
              <p className="mono lk-target">
                {connect.target}
                {connect.via && ` · via ${connect.via}`}
              </p>
              <p className="dim">
                This came from a link. Hopkeel found the host in your vaults; nothing connects until you choose.
              </p>
            </>
          }
          onClose={() => setConnect(null)}
          onConfirm={async () => {
            useSessions.getState().open({ hostId: connect.host_id }, connect.label);
            return null;
          }}
        />
      )}
      {note && (
        <div className="lk-note" role="status">
          <Icon name="alert" />
          <span>
            <b>{note.title}</b>
            <span className="dim">{note.detail}</span>
          </span>
          <IconButton icon="close" label="Dismiss notice" onClick={() => setNote(null)} />
        </div>
      )}
    </>
  );
}
