import { Popover } from "@base-ui/react/popover";
import { useId, useState, type RefObject } from "react";
import { Icon } from "../../app/icons";
import type { GuacClipboard } from "../../bindings";
import { useSessions } from "../../state/sessions";
import { toRemote, toThisComputer, type Remote } from "./remoteClient";
import { useRemote } from "./store";

/** What the server's clipboard setting means here, in the panel's head. */
export const CLIP_WORDS: Readonly<Record<GuacClipboard, string>> = {
  Both: "synced both ways",
  ToThisComputer: "from the remote to this computer",
  ToRemote: "from this computer to the remote",
  Off: "not shared",
};

/** The toolbar's Clipboard button and its panel (board GuacSession): what the desktop last copied, copy it here, or
 * send text to it. Each way works only as the server's setting allows; the core enforces the same. The text lives in
 * the tab's state only. */
export function ClipboardPanel({
  sessionId,
  engine,
  text,
  setText,
}: Readonly<{
  sessionId: string;
  engine: RefObject<Remote | null>;
  text: string;
  setText: (t: string) => void;
}>) {
  const [open, setOpen] = useState(false);
  const serverId = useSessions((s) => s.sessions[sessionId]?.target.remote?.serverId);
  const mode = useRemote((s) => s.servers.find((x) => x.id === serverId)?.clipboard ?? "Off");
  const [done, setDone] = useState<string | null>(null);
  const id = useId();
  const here = toThisComputer(mode);
  const there = toRemote(mode);
  return (
    <Popover.Root
      open={open}
      onOpenChange={(o) => {
        setOpen(o);
        setDone(null);
      }}
    >
      <Popover.Trigger className="ibtn" aria-label="Clipboard" title="Clipboard" aria-pressed={open}>
        <Icon name="clipboard" />
      </Popover.Trigger>
      <Popover.Portal>
        <Popover.Positioner side="bottom" align="center" sideOffset={10} collisionPadding={8}>
          <Popover.Popup className="rd-clip" aria-label="Clipboard">
            <div className="rd-clip-head">
              <strong>Clipboard</strong>
              <span className="rd-dim">{CLIP_WORDS[mode]}</span>
            </div>
            {mode === "Off" && (
              <p className="rd-dim rd-clip-note">Change it in Settings › Remote desktop, for this server.</p>
            )}
            <label className="rd-clip-label" htmlFor={id}>
              Remote clipboard
            </label>
            <textarea
              id={id}
              className="rd-clip-text"
              rows={3}
              value={text}
              placeholder={here ? "Nothing copied on the remote desktop yet." : ""}
              onChange={(e) => setText(e.target.value)}
            />
            {done && (
              <span role="status" className="rd-dim">
                {done}
              </span>
            )}
            <div className="rd-clip-acts">
              <button
                type="button"
                className="btn btn-sm"
                disabled={!here || !text}
                onClick={() =>
                  void navigator.clipboard
                    ?.writeText(text)
                    .then(() => setDone("Copied to this computer."))
                    .catch(() => setDone("Couldn't copy to this computer."))
                }
              >
                Copy to this computer
              </button>
              <button
                type="button"
                className="btn btn-sm"
                disabled={!there || !text}
                onClick={() => {
                  engine.current?.pushClipboard(text);
                  setDone("Sent to the remote clipboard.");
                }}
              >
                Send text
              </button>
            </div>
          </Popover.Popup>
        </Popover.Positioner>
      </Popover.Portal>
    </Popover.Root>
  );
}
