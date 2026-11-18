import { FitAddon } from "@xterm/addon-fit";
import { SearchAddon } from "@xterm/addon-search";
import { Unicode11Addon } from "@xterm/addon-unicode11";
import { WebLinksAddon } from "@xterm/addon-web-links";
import { WebglAddon } from "@xterm/addon-webgl";
import { Terminal } from "@xterm/xterm";
import "@xterm/xterm/css/xterm.css";
import { useEffect, useRef, useState } from "react";
import { HOP_LABEL, useSessions } from "../../state/sessions";
import { MismatchPanel } from "../prompts/HostKeyDialog";
import { IS_MAC } from "../../app/platform";
import { isCloseTabShortcut, isRailShortcut, isHostsShortcut, isPaletteShortcut } from "../../app/Tabs";
import { isDirect, useChainHops } from "../../app/tabInfo";
import { useUi } from "../../state/ui";
import { Rail } from "../rail/Rail";
import "./terminal.css";
import { useSession } from "./useSession";

export function TerminalView({ sessionId }: { sessionId: string }) {
  const s = useSessions((x) => x.sessions[sessionId]);
  const reconnect = useSessions((x) => x.reconnect);
  const host = useRef<HTMLDivElement>(null);
  const [term, setTerm] = useState<Terminal | null>(null);
  const search = useRef<SearchAddon | null>(null);
  const [searching, setSearching] = useState(false);
  const [toast, setToast] = useState<string | null>(null);
  const refit = useRef(() => {});
  const railOpen = useUi((x) => x.railOpen);
  // The panel changes the terminal's width; fit after that commit rather than wait for the observer.
  useEffect(() => {
    refit.current();
    // oxlint-disable-next-line react/exhaustive-effect-dependencies -- railOpen is the trigger: refit once the new layout is committed
  }, [railOpen]);

  useEffect(() => {
    function init() {
      const el = host.current;
      if (!el) return () => {};
      const t = new Terminal({
        fontFamily: "JetBrains Mono, monospace",
        fontSize: 14,
        allowProposedApi: true,
        cursorBlink: true,
        // The terminal is dark in both themes, so its own scrollbar slider uses the dark --scroll-thumb values.
        theme: {
          background: "#0B0D10",
          foreground: "#D7DCE3",
          cursor: "#5EEAD4",
          scrollbarSliderBackground: "#626b79",
          scrollbarSliderHoverBackground: "#7d8696",
          scrollbarSliderActiveBackground: "#7d8696",
        },
      });
      const fit = new FitAddon();
      const find = new SearchAddon();
      search.current = find;
      t.loadAddon(fit);
      t.loadAddon(find);
      t.loadAddon(new Unicode11Addon());
      t.unicode.activeVersion = "11";
      // shortcut: links are not opened in M1 (no opener plugin/capability yet); revisit with the opener plugin and a confirm.
      t.loadAddon(
        new WebLinksAddon(() => {
          setToast("Opening links arrives later");
          setTimeout(() => setToast(null), 2500);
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
        ro.disconnect();
        t.dispose();
        setTerm(null);
      };
    }
    let cancelled = false;
    let cleanup = () => {};
    // Measure the mono font only once it is loaded, or cell size is wrong until the next resize.
    const ready = document.fonts?.load("14px 'JetBrains Mono'").catch(() => {}) ?? Promise.resolve();
    void ready.then(() => {
      if (!cancelled) cleanup = init();
    });
    return () => {
      cancelled = true;
      cleanup();
    };
  }, []);

  useEffect(() => {
    // oxlint-disable-next-line react/immutability -- xterm options are its imperative API, not React data
    if (term) term.options.disableStdin = s?.state === "closed";
  }, [term, s?.state]);

  useSession(sessionId, term);
  const hops = useChainHops(s?.hostId);
  if (!s) return null;
  const connecting = s.state === "connecting";
  const mismatch = s.error?.kind === "HostKeyMismatch";
  const chain = s.progress.map((p) => p.label);

  return (
    <div className="tv-wrap">
      <div className="tv canvas">
        {/* A direct connection has no hop line (owner, 2026-11-18). */}
        {!isDirect(s, hops) && (
          <div className="tv-chain" aria-label="Connection chain">
            <span className="dim">via</span>
            {chain.length ? (
              chain.map((l, i) => (
                <span key={i}>
                  {i > 0 && <span className="dim"> › </span>}
                  {l}
                </span>
              ))
            ) : (
              <span className="dim">{s.title}</span>
            )}
          </div>
        )}
        <div className="tv-body">
          <div ref={host} className="tv-term" role="region" aria-label="Terminal" />
          {searching && (
            <div className="tv-search" role="search">
              <input
                autoFocus
                aria-label="Search terminal"
                placeholder="Find"
                onChange={(e) => search.current?.findNext(e.target.value, { incremental: true })}
                onKeyDown={(e) => {
                  if (e.key === "Escape") {
                    setSearching(false);
                    term?.focus();
                  } else if (e.key === "Enter")
                    search.current?.[e.shiftKey ? "findPrevious" : "findNext"]((e.target as HTMLInputElement).value);
                }}
              />
            </div>
          )}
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
        <footer className="tv-foot">
          <span>{s.state === "up" ? "Connected" : s.state === "closed" ? "Closed" : "Connecting"}</span>
          {s.warnings.length > 0 && (
            <span className="warn" title={s.warnings.join("\n")}>
              {s.warnings.length} warning(s): {s.warnings[s.warnings.length - 1]}
            </span>
          )}
        </footer>
      </div>
      <Rail tabId={sessionId} hostId={s.hostId} session={s} />
    </div>
  );
}
