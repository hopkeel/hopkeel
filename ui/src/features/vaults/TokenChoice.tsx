import { useState } from "react";
import { create } from "zustand";
import { commands, type TokenChoiceDto } from "../../bindings";
import { errText } from "../../state/hosts";
import { Modal } from "../hosts/common";
import { notify } from "../notify/store";
import "../unlock/unlock.css";

/** The vault whose access token the person is choosing (board UsabilityTokenFollows 1b), or null. */
export const useTokenChoice = create<{ open: TokenChoiceDto | null }>(() => ({ open: null }));

const MOVED = "token-moved";
const choiceKey = (vaultId: string) => `token-choice:${vaultId}`;
let running = false;

/** Owner ruling S(c): names this computer's access tokens for all the person's devices (a notice says so once) and
 * asks, as an action item, which token a vault uses where two devices hold different ones. */
export async function checkTokenMoves() {
  if (running) return;
  running = true;
  try {
    const m = await commands.tokenMoves();
    if (m.moved.length > 0)
      notify.post({
        key: MOVED,
        kind: "notice",
        title: "Your access tokens now follow you",
        source: "Vaults",
        glyph: "lock",
        meta: m.moved,
        place: "All your devices and your recovery key now sign in with the same token for these vaults",
        link: {},
        actions: [],
      });
    for (const c of m.choose)
      notify.post({
        key: choiceKey(c.vault_id),
        kind: "action",
        title: `Which account should ${c.name} use?`,
        source: c.name,
        glyph: "lock",
        link: { vault: { id: c.vault_id, section: "settings" } },
        actions: [{ label: "Choose…", primary: true, dialog: true, run: () => useTokenChoice.setState({ open: c }) }],
      });
  } catch {
    // Locked or offline: the next round tries again.
  } finally {
    running = false;
  }
}

/** Board UsabilityTokenFollows 1b: this computer and another device hold different tokens for a vault; one is kept
 * for every device. The account each signs in as isn't named yet (it needs the server's word on whose token it is). */
export function TokenChoice() {
  const c = useTokenChoice((s) => s.open);
  if (!c) return null;
  return <ChoiceDialog key={c.vault_id} c={c} />;
}

function ChoiceDialog({ c }: Readonly<{ c: TokenChoiceDto }>) {
  const [picked, setPicked] = useState(c.tokens[0] ?? "");
  const [err, setErr] = useState<string | null>(null);
  const close = () => useTokenChoice.setState({ open: null });
  const others = c.tokens.filter((t) => t !== c.this_computer);
  const label = (t: string) =>
    t === c.this_computer
      ? "This computer's token"
      : others.length > 1
        ? `Another device's token (${others.indexOf(t) + 1} of ${others.length})`
        : "Another device's token";
  const use = () =>
    void commands.chooseToken(c.vault_id, picked).then(
      () => {
        const id = notify.find(choiceKey(c.vault_id));
        if (id) notify.resolve(id);
        close();
      },
      (e: unknown) => setErr(errText(e)),
    );
  return (
    <Modal title={`Which account should ${c.name} use?`} onClose={close}>
      <p className="dim">
        {c.this_computer ? "This computer and another of your devices" : "Your devices"} each have their own access
        token for {c.name}, and they may sign in as different accounts. From now on, all your devices use one.
      </p>
      <div role="radiogroup" aria-label="Access tokens" className="restore-pick">
        {c.tokens.map((t) => (
          <label key={t}>
            <input type="radio" name="token" checked={picked === t} onChange={() => setPicked(t)} />
            <span>{label(t)}</span>
          </label>
        ))}
      </div>
      <p className="dim small">The other token stays valid on the server until you revoke it there.</p>
      {err && (
        <p role="alert" className="err">
          {err}
        </p>
      )}
      <div className="dlg-actions">
        <button type="button" className="btn" onClick={close}>
          Later
        </button>
        <button type="button" className="btn btn-primary" disabled={!picked} onClick={use}>
          Use this one everywhere
        </button>
      </div>
    </Modal>
  );
}
