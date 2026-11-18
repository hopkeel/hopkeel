import { listen } from "@tauri-apps/api/event";
import { useEffect, useState } from "react";
import { commands, PROMPT_EVENT, type PromptRequest, type PromptResponse } from "../../bindings";
import { isPromptRequest } from "../../app/guards";
import { useUi } from "../../state/ui";
import { AuthPromptDialog } from "./AuthPromptDialog";
import { HostKeyDialog } from "./HostKeyDialog";

/** Shows backend prompts one at a time. Mount once in the app shell. */
export function PromptHost() {
  const [queue, setQueue] = useState<PromptRequest[]>([]);
  useEffect(() => {
    // The payload is checked before it is queued (TS-10); a malformed one is dropped.
    const un = listen<unknown>(PROMPT_EVENT, ({ payload }) => {
      if (isPromptRequest(payload)) setQueue((q) => [...q, payload]);
    });
    return () => {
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

  const cur = queue[0];
  if (!cur) return null;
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
      onSubmit={(a) =>
        respond(
          k.type === "Passphrase" ? { type: "Passphrase", value: a?.[0] ?? null } : { type: "Answers", value: a ?? [] },
        )
      }
    />
  );
}
