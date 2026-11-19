import { listen } from "@tauri-apps/api/event";
import { useEffect, useState } from "react";
import { commands, PROMPT_EVENT, type PromptRequest, type PromptResponse } from "../../bindings";
import { isPromptRequest } from "../../app/guards";
import { useUi } from "../../state/ui";
import { AuthPromptDialog } from "./AuthPromptDialog";
import { isDismissed, onDismiss } from "./dismiss";
import { HostKeyDialog } from "./HostKeyDialog";

/** `waited`: it arrived while another prompt was showing, so a code filled into it may have expired. */
type Queued = { req: PromptRequest; waited: boolean };

/** Shows backend prompts one at a time. Mount once in the app shell. */
export function PromptHost() {
  const [queue, setQueue] = useState<Queued[]>([]);
  useEffect(() => {
    // The payload is checked before it is queued (TS-10); a malformed one is dropped.
    const un = listen<unknown>(PROMPT_EVENT, ({ payload }) => {
      if (isPromptRequest(payload) && !isDismissed(payload.attempt))
        setQueue((q) => [...q, { req: payload, waited: q.length > 0 }]);
    });
    // A cancelled connect's prompts are gone in the backend: close them without answering.
    const off = onDismiss((a) => setQueue((q) => q.filter((x) => x.req.attempt !== a)));
    return () => {
      off();
      un.then((f) => f());
    };
  }, []);

  // The backend rejects pending prompts on lock; drop them from the UI too.
  const locks = useUi((s) => s.locks);
  const [seenLocks, setSeenLocks] = useState(locks);
  if (locks !== seenLocks) {
    setSeenLocks(locks);
    setQueue([]);
  }

  const head = queue[0];
  if (!head) return null;
  const cur = head.req;
  const respond = (r: PromptResponse) => {
    setQueue((q) => q.slice(1));
    // NotFound (expired after the backend's 110 s timeout) is dismissed quietly.
    commands.respondPrompt(cur.prompt_id, r).catch(() => {});
  };
  const k = cur.kind;
  if (k.type === "HostKey")
    return <HostKeyDialog key={cur.prompt_id} info={k} onChoose={(value) => respond({ type: "HostKey", value })} />;
  return (
    <AuthPromptDialog
      key={cur.prompt_id}
      kind={k}
      waited={head.waited}
      onRefresh={() => commands.promptCode(cur.prompt_id)}
      onSubmit={(a) =>
        respond(
          k.type === "Passphrase" ? { type: "Passphrase", value: a?.[0] ?? null } : { type: "Answers", value: a ?? [] },
        )
      }
    />
  );
}
