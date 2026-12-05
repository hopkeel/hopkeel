import { useState } from "react";
import { BlockedHint, Flyover } from "../hosts/common";
import { addServer } from "./store";

/** Add server (M3b G4): a name and the server's address. Once added, the app asks it how it signs in, and Settings
 * says so beside it. A refusal keeps the fields so the address can be corrected. */
export function AddServer({ onClose }: Readonly<{ onClose: () => void }>) {
  const [name, setName] = useState("");
  const [url, setUrl] = useState("");
  const [busy, setBusy] = useState(false);
  const [fail, setFail] = useState<string | null>(null);
  const gap = !name.trim() ? "Enter a name" : !url.trim() ? "Enter the server's address" : null;

  async function submit() {
    if (gap || busy) return;
    setBusy(true);
    setFail(null);
    const why = await addServer(name, url);
    setBusy(false);
    if (why) setFail(why);
    else onClose();
  }

  return (
    <Flyover
      title="Add server"
      subtitle="Remote desktop"
      onClose={onClose}
      footer={
        <>
          <BlockedHint reason={gap} />
          <button type="button" className="btn" onClick={onClose}>
            Cancel
          </button>
          <button
            type="submit"
            form="guac-add"
            className="btn btn-primary"
            disabled={busy || !!gap}
            title={gap ?? undefined}
          >
            Add server
          </button>
        </>
      }
    >
      <form
        id="guac-add"
        className="editor"
        onSubmit={(e) => {
          e.preventDefault();
          void submit();
        }}
      >
        {fail && (
          <div role="alert" className="banner v-fail">
            <span>
              <b>Couldn't add the server.</b> {fail}
            </span>
          </div>
        )}
        <label>
          Name
          <input value={name} placeholder="Work desktops" onChange={(e) => setName(e.target.value)} />
        </label>
        <label>
          Address
          <input
            className="mono"
            value={url}
            spellCheck={false}
            inputMode="url"
            placeholder="https://desktops.example.com/guacamole/"
            aria-describedby="guac-add-help"
            onChange={(e) => setUrl(e.target.value)}
          />
        </label>
        <span className="hint dim small" id="guac-add-help">
          The address you open the server at in a browser. It must start with https.
        </span>
        {busy && (
          <p role="status" className="dim small">
            Adding the server…
          </p>
        )}
      </form>
    </Flyover>
  );
}
