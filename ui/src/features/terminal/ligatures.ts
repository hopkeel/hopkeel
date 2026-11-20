import type { Terminal } from "@xterm/xterm";
import { useEffect, type RefObject } from "react";
import { useSettings } from "../../state/tabs";

/**
 * Settings › Terminal › Font ligatures: xterm's ligatures addon, fetched and loaded only while the setting is on and
 * disposed when it is turned off (R-05). The WebGL renderer is reloaded after each change, so its glyph atlas picks
 * up the font features. In a webview it joins the addon's built-in list of sequences (=>, !=, ->, …) where the font
 * draws them as one glyph; it cannot read the font file itself.
 */
export function useLigatures(term: Terminal | null, reloadGl: RefObject<() => void>) {
  const on = useSettings((s) => s.ligatures);
  useEffect(() => {
    if (!term || !on) return;
    let addon: { dispose(): void } | null = null;
    let gone = false;
    import("@xterm/addon-ligatures").then(
      ({ LigaturesAddon }) => {
        if (gone) return;
        const a = new LigaturesAddon();
        term.loadAddon(a);
        addon = a;
        reloadGl.current?.();
      },
      () => {
        /* not loaded: plain glyphs */
      },
    );
    return () => {
      gone = true;
      if (!addon) return;
      addon.dispose();
      // oxlint-disable-next-line react-hooks/exhaustive-deps -- the loader as it is now: a no-op once the terminal is disposed
      reloadGl.current?.();
    };
  }, [term, on, reloadGl]);
}
