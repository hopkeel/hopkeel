import { useEffect, useRef, useState } from "react";
import { commands, type TotpCode, type TotpFrom, type TotpTarget } from "../../bindings";
import { errText } from "../../state/hosts";
import { levelName } from "../hosts/common";

/** "482 913", "1234 5678": groups of three or four digits. */
export const formatCode = (c: string) =>
  c.length === 8 ? `${c.slice(0, 4)} ${c.slice(4)}` : `${c.slice(0, 3)} ${c.slice(3)}`;

/** The level a code is inherited from, as the editors' "from …" caption names it. */
export const fromText = (f: TotpFrom) =>
  f.type === "Folder" ? levelName(f.value) : f.type === "Identity" ? `identity ${f.value}` : "here";

export type TotpState = { code: TotpCode | null | undefined; err: string | null; reload: () => void };

/**
 * The current code for `target` (null: none resolves; undefined: loading), refetched once at each period boundary by a
 * single timer. `target` must be referentially stable (memoise it), or this refetches every render.
 */
export function useTotpCode(target: TotpTarget | null): TotpState {
  const [code, setCode] = useState<TotpCode | null | undefined>(undefined);
  const [err, setErr] = useState<string | null>(null);
  const reloadNow = useRef(() => {});
  // Another target: forget the old code at once (adjusted during render, not in the effect).
  const [seen, setSeen] = useState(target);
  if (seen !== target) {
    setSeen(target);
    setCode(undefined);
    setErr(null);
  }
  useEffect(() => {
    if (!target) return;
    let live = true;
    let timer: ReturnType<typeof setTimeout> | undefined;
    const load = () =>
      commands.totpCode(target).then(
        (c) => {
          if (!live) return;
          setCode(c);
          setErr(null);
          clearTimeout(timer);
          // A little past the boundary, so the server side has moved to the next step.
          if (c) timer = setTimeout(load, c.remaining * 1000 + 50);
        },
        (e) => {
          if (live) setErr(errText(e));
        },
      );
    reloadNow.current = load;
    load();
    return () => {
      live = false;
      clearTimeout(timer);
      reloadNow.current = () => {};
    };
  }, [target]);
  return { code: target ? code : null, err, reload: () => reloadNow.current() };
}
