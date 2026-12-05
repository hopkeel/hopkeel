import { FitAddon } from "@xterm/addon-fit";
import { SearchAddon } from "@xterm/addon-search";
import { useEntered } from "../../theme/useEntered";
import { Unicode11Addon } from "@xterm/addon-unicode11";
import { WebLinksAddon } from "@xterm/addon-web-links";
import { WebglAddon } from "@xterm/addon-webgl";
import { Terminal } from "@xterm/xterm";
import "@xterm/xterm/css/xterm.css";
import { useEffect, useRef, useState, type KeyboardEvent } from "react";
import { copyText } from "../../app/clipboard";
import { ItemMenu, isMenuKey, useItemMenu, type MenuItem } from "../../app/ItemMenu";
import { useSettings } from "../../state/tabs";
import { useSessions } from "../../state/sessions";
import { ConnectLayer } from "../connect/ConnectLayer";
import { IS_MAC } from "../../app/platform";
import {
  isCloseTabShortcut,
  isRailShortcut,
  isHostsShortcut,
  isNextTabShortcut,
  isPaletteShortcut,
} from "../../app/Tabs";
import { isBarShortcut, isBrowseFilesShortcut, isNewHostShortcut, isSettingsShortcut } from "../../app/shortcuts";
import { useHosts } from "../../state/hosts";
import { useRailShown } from "../../state/ui";
import {
  focusNeighbor,
  holdUserInput,
  markComposed,
  markUserInput,
  registerPaster,
  releaseUserInput,
  type Edge,
} from "../panes/panes";
import { focusViewNeighbor } from "../split/split";
import { IdleCard } from "./IdleCard";
import { useLigatures } from "./ligatures";
import { requestPaste } from "./pasteGuard";
import { registerTermActions, termActions } from "./termActions";
import { termMenuItems } from "./TermMenu";
import "./terminal.css";
import { termOptions } from "./termOptions";
import { THEMES, termFrame } from "./themes";
import { useSession } from "./useSession";
import { currentTermTheme, useTermTheme } from "./useTermTheme";
import { IconButton } from "../../app/icons";
import { useHighlightMarks, useTaskWatch } from "../session/useTermWatch";

/** P123: when the browser refuses a menu or right-click paste, the key that pastes from the keyboard instead. */
const PASTE_HINT = `Press ${IS_MAC ? "⌘V" : "Ctrl+Shift+V"} to paste`;
const ARROW_EDGE: Partial<Record<string, Edge>> = {
  ArrowLeft: "left",
  ArrowRight: "right",
  ArrowUp: "top",
  ArrowDown: "bottom",
};

/** One session's terminal canvas: a pane of its tab (PaneTree owns the tab's side pane and rail). */
export function TerminalView({ sessionId }: { sessionId: string }) {
  const s = useSessions((x) => x.sessions[sessionId]);
  const host = useRef<HTMLDivElement>(null);
  const [term, setTerm] = useState<Terminal | null>(null);
  const search = useRef<SearchAddon | null>(null);
  const [searching, setSearching] = useState(false);
  const [toast, setToast] = useState<string | null>(null);
  // How many of the session's warnings the user has dismissed; a later warning shows again.
  const [seenWarnings, setSeenWarnings] = useState(0);
  const refit = useRef(() => {});
  // Reloads the WebGL renderer (ligatures change how its glyphs are drawn); a no-op once the terminal is gone.
  const reloadGl = useRef(() => {});
  // Stable, and reads the loader at call time, so the ligatures effect never reads a ref's `.current` itself (R-02).
  const [reloadLigatures] = useState(() => () => reloadGl.current());
  const tab = useSessions((x) => x.sessions[sessionId]?.tab ?? null);
  // A closing text menu gives focus back to the terminal; an item that moved it on (the find bar, the paste dialog)
  // keeps it, as ItemMenu leaves focus that already left the menu.
  const menu = useItemMenu(() => term?.textarea ?? false);
  // Shift+F10 / the Menu key, from xterm's key handler (set up once per terminal): opens this render's menu.
  // The text menu's items, taken as it opens (the selection then), never during render.
  const [menuItems, setMenuItems] = useState<readonly MenuItem[]>([]);
  const menuKey = useRef((_e: globalThis.KeyboardEvent) => {});
  useEffect(() => {
    menuKey.current = (e) => {
      setMenuItems(termMenuItems(sessionId, tab, () => term?.textarea));
      menu.onKey("", e);
    };
  });
  const railOpen = useRailShown();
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
      // On macOS Option forces selection under mouse reporting (Shift elsewhere, xterm's default); the right-click
      // check below uses the same modifier.
      const t = new Terminal({
        ...opts,
        theme,
        allowProposedApi: true,
        cursorBlink: true,
        macOptionClickForcesSelection: true,
      });
      const fit = new FitAddon();
      const find = new SearchAddon();
      search.current = find;
      t.loadAddon(fit);
      t.loadAddon(find);
      t.loadAddon(new Unicode11Addon());
      t.unicode.activeVersion = "11";
      // shortcut: links are not opened in M1 (no opener plugin/capability yet); revisit with the opener plugin and a confirm.
      let toastTimer: ReturnType<typeof setTimeout> | undefined;
      const flash = (text: string) => {
        setToast(text);
        clearTimeout(toastTimer);
        toastTimer = setTimeout(() => setToast(null), 2500);
      };
      t.loadAddon(new WebLinksAddon(() => flash("Opening links arrives later")));
      t.open(el);
      let gl: WebglAddon | null = null;
      const loadGl = () => {
        gl?.dispose();
        gl = null;
        try {
          const g = new WebglAddon();
          // Continue on the DOM renderer, painted now rather than on the next dirty row.
          g.onContextLoss(() => {
            g.dispose();
            if (gl === g) gl = null;
            t.refresh(0, t.rows - 1);
          });
          t.loadAddon(g);
          gl = g;
        } catch {
          /* no WebGL: DOM renderer */
        }
      };
      loadGl();
      reloadGl.current = loadGl;
      t.attachCustomKeyEventHandler((e) => {
        // Cmd+F on macOS, Ctrl+Shift+F elsewhere: plain Ctrl+F must reach the shell.
        const wantFind = IS_MAC ? e.metaKey && !e.ctrlKey : e.ctrlKey && e.shiftKey;
        if (
          isHostsShortcut(e) ||
          isPaletteShortcut(e, true) ||
          isRailShortcut(e) ||
          isCloseTabShortcut(e, true) ||
          isNextTabShortcut(e) ||
          isNewHostShortcut(e) ||
          isSettingsShortcut(e) ||
          isBrowseFilesShortcut(e) ||
          // Only while the tabs are on the left: on top the key is the shell's.
          (isBarShortcut(e) && useSettings.getState().tabMode === "left")
        )
          return false; // let the app handle it
        // Alt+arrow moves to the next pane of a split tab, unless a full-screen program (alternate screen) has the keys.
        const edge = ARROW_EDGE[e.key];
        const plainAlt = e.altKey && !e.ctrlKey && !e.metaKey && !e.shiftKey;
        if (e.type === "keydown" && edge && plainAlt && t.buffer.active.type !== "alternate") {
          const ownTab = useSessions.getState().sessions[sessionId]?.tab;
          // Past the tab's own panes, the next pane of the view it shares the screen with.
          if (focusNeighbor(sessionId, edge) || (ownTab !== undefined && focusViewNeighbor(ownTab, edge))) {
            e.preventDefault(); // Alt+Left is history Back in a webview
            return false;
          }
        }
        // Shift+F10 or the Menu key opens the terminal's text menu at the cursor (A-09); its keyup goes nowhere either.
        if (isMenuKey(e)) {
          if (e.type === "keydown") menuKey.current(e);
          return false;
        }
        if (e.type === "keydown" && wantFind && e.key.toLowerCase() === "f") {
          setSearching(true);
          return false;
        }
        // The key goes to the terminal: what xterm emits for it now is the user's (broadcast may fan it out).
        // A keyup, or a key the IME still owns, keeps a pending IME commit match (WebKit, ui-a I3).
        // keyCode is deprecated, but 229 is how WebKit flags an IME key once isComposing is already false.
        markUserInput(sessionId, e.type === "keydown" && !e.isComposing && e.keyCode !== 229);
        return true;
      });
      // Paste (keyboard, middle-click, context menu) is taken here, before xterm, and pasted through xterm's own paste
      // into this pane and each broadcast target (P33): every terminal brackets it per its own mode.
      const unregisterPaster = registerPaster(sessionId, (text) => t.paste(text));
      const onPaste = (e: ClipboardEvent) => {
        const text = e.clipboardData?.getData("text/plain") ?? "";
        e.preventDefault();
        e.stopPropagation();
        requestPaste(sessionId, text);
      };
      const copy = () => void copyText(t.getSelection()).catch(() => flash("Copy failed"));
      const unregisterActions = registerTermActions(sessionId, {
        hasSelection: () => t.hasSelection(),
        copy,
        // P123: the browser's own read, called inside the click (the user's gesture); Hopkeel has no command that
        // returns the clipboard. Refused or missing: name the paste key and focus the terminal, never another path.
        paste: () => {
          const refused = () => {
            flash(PASTE_HINT);
            t.focus();
          };
          const read = navigator.clipboard?.readText?.bind(navigator.clipboard);
          if (!read) return refused();
          read().then((text) => requestPaste(sessionId, text), refused);
        },
        pasteSelection: () => requestPaste(sessionId, t.getSelection()),
        selectAll: () => t.selectAll(),
        clear: () => t.clear(),
        find: () => setSearching(true),
      });
      // Copy-on-select: a drag that began in this terminal copies its selection as the button is released, wherever
      // that is. The plain clipboard (copyText), never marked secret: terminal text is not a vault secret.
      let selecting = false;
      const onDown = (e: MouseEvent) => void (selecting = e.button === 0);
      const onUp = () => {
        if (selecting && useSettings.getState().copyOnSelect && t.hasSelection()) copy();
        selecting = false;
      };
      el.addEventListener("mousedown", onDown, true);
      window.addEventListener("mouseup", onUp);
      // Text input (emoji picker, dictation): held from the capture phase until after xterm's own listener on its
      // textarea (listeners on one target run in registration order; microtasks run between them).
      const onInput = () => holdUserInput(sessionId);
      const onInputDone = () => releaseUserInput(sessionId);
      // An IME commits on compositionend, emitted by xterm later.
      const onComposed = (e: CompositionEvent) => markComposed(sessionId, e.data);
      el.addEventListener("paste", onPaste, true);
      el.addEventListener("input", onInput, true);
      t.textarea?.addEventListener("input", onInputDone);
      el.addEventListener("compositionend", onComposed, true);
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
        unregisterPaster();
        unregisterActions();
        el.removeEventListener("mousedown", onDown, true);
        window.removeEventListener("mouseup", onUp);
        reloadGl.current = () => {};
        releaseUserInput(sessionId);
        el.removeEventListener("paste", onPaste, true);
        el.removeEventListener("input", onInput, true);
        t.textarea?.removeEventListener("input", onInputDone);
        el.removeEventListener("compositionend", onComposed, true);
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

  // The running program's title (OSC 0 and 2; xterm leaves OSC 1, the icon name, out). Untrusted: the store sanitises it.
  useEffect(() => {
    if (!term) return;
    const sub = term.onTitleChange((t) => useSessions.getState().setOscTitle(sessionId, t));
    return () => sub.dispose();
  }, [term, sessionId]);

  useSession(sessionId, term);
  useLigatures(term, reloadLigatures);
  const themeId = useTermTheme(sessionId, term);
  useTaskWatch(sessionId, term);
  useHighlightMarks(term, themeId);
  if (!s) return null;
  // Reconnect clears the session's warnings; start counting again (adjusted during render).
  if (s.warnings.length < seenWarnings) setSeenWarnings(0);
  const newWarnings = s.warnings.slice(seenWarnings);

  return (
    <div className="tv canvas" data-term-scheme={THEMES[themeId].scheme} style={termFrame(themeId)}>
      <div className="tv-body">
        {/* Right-click: the text menu, or with "Right-click pastes" a paste (Shift+right-click still opens the menu);
            the program's own while it reports the mouse. */}
        {/* oxlint-disable-next-line jsx-a11y/no-noninteractive-element-interactions -- right-click is a pointer shortcut; Shift+F10 and the Menu key open the same menu from xterm's key handler */}
        <div
          ref={host}
          className="tv-term"
          role="region"
          aria-label="Terminal"
          onContextMenu={(e) => {
            // A program that reports the mouse (a multiplexer, an editor) gets the right button from xterm: leave
            // the click to it, so its own menu and Hopkeel's never both open. With xterm's force-selection modifier
            // (Shift; Option on macOS) the right-click opens our menu. The webview's native menu stays suppressed
            // (A-09); xterm sends the button on mousedown, not here.
            const mouse = !!term && term.modes.mouseTrackingMode !== "none";
            if (mouse && !(IS_MAC ? e.altKey : e.shiftKey)) return e.preventDefault();
            if (!mouse && useSettings.getState().rightClickPaste && !e.shiftKey) {
              e.preventDefault();
              termActions(sessionId)?.paste();
            } else {
              setMenuItems(termMenuItems(sessionId, tab, () => term?.textarea));
              menu.onContextMenu()(e);
            }
          }}
        />
        <ItemMenu m={menu} items={menuItems} menuLabel="Terminal actions" />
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
                <IconButton
                  icon="close"
                  label="Dismiss warnings"
                  className="tv-warn-x"
                  onClick={() => setSeenWarnings(s.warnings.length)}
                />
              </div>
            )}
          </div>
        </div>
        {toast && <TvToast text={toast} />}
        {s.state === "idle" && <IdleCard sessionId={sessionId} />}
        <ConnectLayer id={sessionId} s={s} />
      </div>
    </div>
  );
}

/** The terminal's status toast (copied, pasted): it rises in once, not again when its hidden tab is shown. */
function TvToast({ text }: { text: string }) {
  const ref = useRef<HTMLDivElement>(null);
  const entered = useEntered(ref);
  return (
    <div ref={ref} className="tv-toast toast" role="status" data-entered={entered || undefined}>
      {text}
    </div>
  );
}
