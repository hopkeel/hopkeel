import { FitAddon } from "@xterm/addon-fit";
import { SearchAddon } from "@xterm/addon-search";
import { Unicode11Addon } from "@xterm/addon-unicode11";
import { WebLinksAddon } from "@xterm/addon-web-links";
import { WebglAddon } from "@xterm/addon-webgl";
import { Terminal } from "@xterm/xterm";
import "@xterm/xterm/css/xterm.css";
import { useEffect, useRef, useState, type KeyboardEvent } from "react";
import { HOP_LABEL, useSessions } from "../../state/sessions";
import { MismatchPanel } from "../prompts/HostKeyDialog";
import { IS_MAC } from "../../app/platform";
import { isCloseTabShortcut, isRailShortcut, isHostsShortcut, isPaletteShortcut } from "../../app/Tabs";
import { useHosts } from "../../state/hosts";
import { useUi } from "../../state/ui";
import { Rail } from "../rail/Rail";
import { IdleCard } from "./IdleCard";
import "./terminal.css";
import { termOptions } from "./termOptions";
import { THEMES, termFrame } from "./themes";
import { useSession } from "./useSession";
import { currentTermTheme, useTermTheme } from "./useTermTheme";

export function TerminalView({ sessionId }: { sessionId: string }) {
  const s = useSessions((x) => x.sessions[sessionId]);
  const reconnect = useSessions((x) => x.reconnect);
  const host = useRef<HTMLDivElement>(null);
  const [term, setTerm] = useState<Terminal | null>(null);
  const search = useRef<SearchAddon | null>(null);
  const [searching, setSearching] = useState(false);
  const [toast, setToast] = useState<string | null>(null);
  // How many of the session's warnings the user has dismissed; a later warning shows again.
  const [seenWarnings, setSeenWarnings] = useState(0);
  const refit = useRef(() => {});
  const railOpen = useUi((x) => x.railOpen);
  // The panel changes the terminal's width; fit after that commit rather than wait for the observer.
  useEffect(() => {
    refit.current();
    // oxlint-disable-next-line react/exhaustive-effect-dependencies -- railOpen is the trigger: refit once the new layout is committed
  }, [railOpen]);

  useEffect(() => {
    // The host's resolved settings, taken once when the session opens (quick connect: defaults).
    const { hostId } = useSessions.getState().sessions[sessionId] ?? {};
    const prefs = useHosts.getState().hosts.find((h) => h.id === hostId)?.terminal ?? null;
    const opts = termOptions(prefs);
    function init() {
      const el = host.current;
      if (!el) return () => {};
      const theme = THEMES[currentTermTheme(sessionId)].xterm;
      const t = new Terminal({ ...opts, theme, allowProposedApi: true, cursorBlink: true });
      const fit = new FitAddon();
      const find = new SearchAddon();
      search.current = find;
      t.loadAddon(fit);
      t.loadAddon(find);
      t.loadAddon(new Unicode11Addon());
      t.unicode.activeVersion = "11";
      // shortcut: links are not opened in M1 (no opener plugin/capability yet); revisit with the opener plugin and a confirm.
      let toastTimer: ReturnType<typeof setTimeout> | undefined;
      t.loadAddon(
        new WebLinksAddon(() => {
          setToast("Opening links arrives later");
          clearTimeout(toastTimer);
          toastTimer = setTimeout(() => setToast(null), 2500);
        }),
      );
      t.open(el);
      try {
        const gl = new WebglAddon();
        // Continue on the DOM renderer, painted now rather than on the next dirty row.
        gl.onContextLoss(() => {
          gl.dispose();
          t.refresh(0, t.rows - 1);
        });
        t.loadAddon(gl);
      } catch {
        /* no WebGL: DOM renderer */
      }
      t.attachCustomKeyEventHandler((e) => {
        // Cmd+F on macOS, Ctrl+Shift+F elsewhere: plain Ctrl+F must reach the shell.
        const wantFind = IS_MAC ? e.metaKey && !e.ctrlKey : e.ctrlKey && e.shiftKey;
        if (isHostsShortcut(e) || isPaletteShortcut(e, true) || isRailShortcut(e) || isCloseTabShortcut(e, true))
          return false; // let the app handle it
        if (e.type === "keydown" && wantFind && e.key.toLowerCase() === "f") {
          setSearching(true);
          return false;
        }
        return true;
      });
      // A hidden tab (display:none) measures 0x0; fitting then would shrink the remote PTY to 2x1.
      // A WebGL canvas can lose its pixels while hidden and fit() repaints nothing at an unchanged size,
      // so the first fit after being hidden repaints every row.
      let wasHidden = true;
      const fitIfVisible = () => {
        const h = host.current;
        if (!h || h.clientWidth === 0 || h.clientHeight === 0) {
          wasHidden = true;
          return;
        }
        fit.fit();
        if (wasHidden) t.refresh(0, t.rows - 1);
        wasHidden = false;
      };
      refit.current = fitIfVisible;
      fitIfVisible();
      const ro = new ResizeObserver(fitIfVisible); // fires again when the tab is shown; useSession debounces the backend resize
      ro.observe(el);
      setTerm(t);
      return () => {
        clearTimeout(toastTimer);
        ro.disconnect();
        t.dispose();
        setTerm(null);
      };
    }
    let cancelled = false;
    let cleanup = () => {};
    // Measure the font only once it is loaded, or the cell size (and so the PTY size sent with connect) is wrong.
    const ready = document.fonts?.load(`${opts.fontSize}px ${opts.fontFamily}`).catch(() => {}) ?? Promise.resolve();
    void ready.then(() => {
      if (!cancelled) cleanup = init();
    });
    return () => {
      cancelled = true;
      cleanup();
    };
  }, [sessionId]);

  useEffect(() => {
    // oxlint-disable-next-line react/immutability -- xterm options are its imperative API, not React data
    if (term) term.options.disableStdin = s?.state === "closed" || s?.state === "idle";
  }, [term, s?.state]);

  useSession(sessionId, term);
  const themeId = useTermTheme(sessionId, term);
  if (!s) return null;
  // Reconnect clears the session's warnings; start counting again (adjusted during render).
  if (s.warnings.length < seenWarnings) setSeenWarnings(0);
  const newWarnings = s.warnings.slice(seenWarnings);
  const connecting = s.state === "connecting";
  const mismatch = s.error?.kind === "HostKeyMismatch";

  return (
    <div className="tv-wrap">
      <div className="tv canvas" data-term-scheme={THEMES[themeId].scheme} style={termFrame(themeId)}>
        <div className="tv-body">
          <div ref={host} className="tv-term" role="region" aria-label="Terminal" />
          {/* Top-right corner: search and session warnings, stacked; it lets clicks through to the terminal. */}
          <div className="tv-corner">
            {searching && (
              <div className="tv-search" role="search">
                <input
                  autoFocus
                  aria-label="Search terminal"
                  placeholder="Find"
                  onChange={(e) => search.current?.findNext(e.target.value, { incremental: true })}
                  onKeyDown={(e: KeyboardEvent<HTMLInputElement>) => {
                    if (e.key === "Escape") {
                      setSearching(false);
                      term?.focus();
                    } else if (e.key === "Enter")
                      search.current?.[e.shiftKey ? "findPrevious" : "findNext"](e.currentTarget.value);
                  }}
                />
              </div>
            )}
            {/* Always mounted, so inserting a warning is announced. E.g. an accepted host key that was not saved. */}
            <div role="status" className="tv-warn-live">
              {newWarnings.length > 0 && (
                <div className="tv-warn">
                  <span title={newWarnings.join("\n")}>
                    {newWarnings.length} warning(s): {newWarnings[newWarnings.length - 1]}
                  </span>
                  <button
                    className="tv-warn-x"
                    aria-label="Dismiss warnings"
                    onClick={() => setSeenWarnings(s.warnings.length)}
                  >
                    ×
                  </button>
                </div>
              )}
            </div>
          </div>
          {toast && (
            <div className="tv-toast" role="status">
              {toast}
            </div>
          )}
          {connecting && (
            <ol className="tv-hops" aria-label="Connection progress">
              <li className="hops-title">Connecting to {s.title}</li>
              {s.progress.length === 0 && <li className="dim">Starting…</li>}
              {s.progress.map((p) => (
                <li key={p.hop_index} data-state={p.state.type}>
                  <strong>{p.label}</strong>
                  <span className={p.state.type === "Failed" ? "bad" : "dim"}>
                    {p.state.type === "Failed" ? p.state.data : HOP_LABEL[p.state.type]}
                  </span>
                </li>
              ))}
            </ol>
          )}
          {s.state === "idle" && <IdleCard sessionId={sessionId} />}
          {s.state === "closed" && (
            <div className="tv-closed" role="status">
              {mismatch && s.error ? (
                <MismatchPanel error={s.error} />
              ) : (
                <>
                  <p>{s.error?.message ?? s.reason ?? "Session closed"}</p>
                  <button className="btn btn-primary" onClick={() => reconnect(sessionId)}>
                    Reconnect
                  </button>
                </>
              )}
            </div>
          )}
        </div>
      </div>
      <Rail tabId={sessionId} hostId={s.hostId} session={s} />
    </div>
  );
}
