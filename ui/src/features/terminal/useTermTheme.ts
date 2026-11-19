import type { Terminal } from "@xterm/xterm";
import { useEffect, useSyncExternalStore } from "react";
import { useSessions } from "../../state/sessions";
import { useSettings } from "../../state/tabs";
import { onTheme, resolvedTheme } from "../../theme/theme";
import { THEMES, resolveTermTheme, type ThemeId } from "./themes";

/** The theme a session's terminal shows now (for building xterm before React has rendered it). */
export const currentTermTheme = (sessionId: string): ThemeId =>
  resolveTermTheme(
    useSessions.getState().sessions[sessionId]?.termTheme,
    useSettings.getState().termTheme,
    resolvedTheme(),
  );

/**
 * The session's terminal theme, following the Settings default and the app theme live unless its host pins one.
 * With a terminal, also applies it there: only the colours change, so no refit.
 */
export function useTermTheme(sessionId: string, term: Terminal | null): ThemeId {
  const pin = useSessions((x) => x.sessions[sessionId]?.termTheme ?? null);
  const setting = useSettings((s) => s.termTheme);
  const app = useSyncExternalStore(onTheme, resolvedTheme);
  const id = resolveTermTheme(pin, setting, app);
  useEffect(() => {
    // oxlint-disable-next-line react/immutability -- xterm options are its imperative API, not React data
    if (term) term.options.theme = THEMES[id].xterm;
  }, [term, id]);
  return id;
}
