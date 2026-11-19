import { getCurrentWindow } from "@tauri-apps/api/window";
import { useEffect, useState } from "react";
import { flushTabs } from "../state/tabs";

// A refused window call (ACL, platform) has nothing useful to show; the button simply does nothing.
const ignore = () => {};

/** Minimize, maximize/restore and close for the undecorated window (Linux and Windows; macOS keeps its own). */
export function WindowButtons() {
  const [max, setMax] = useState(false);
  useEffect(() => {
    const w = getCurrentWindow();
    let live = true;
    const sync = () =>
      w.isMaximized().then(
        (m) => live && setMax(m),
        () => {},
      );
    void sync();
    const unlisten = w.onResized(() => void sync());
    return () => {
      live = false;
      void unlisten.then(
        (f) => f(),
        () => {},
      );
    };
  }, []);

  return (
    <div className="wc-group">
      <button
        className="wc"
        aria-label="Minimize"
        title="Minimize"
        onClick={() => void getCurrentWindow().minimize().catch(ignore)}
      >
        <svg width="10" height="10" viewBox="0 0 10 10" aria-hidden="true">
          <path d="M0.5 5h9" stroke="currentColor" strokeWidth="1" />
        </svg>
      </button>
      <button
        className="wc"
        aria-label={max ? "Restore" : "Maximize"}
        title={max ? "Restore" : "Maximize"}
        onClick={() => void getCurrentWindow().toggleMaximize().catch(ignore)}
      >
        <svg width="10" height="10" viewBox="0 0 10 10" fill="none" stroke="currentColor" aria-hidden="true">
          {max ? <path d="M2.5 2.5V0.5h7v7h-2M0.5 2.5h7v7h-7z" /> : <rect x="0.5" y="0.5" width="9" height="9" />}
        </svg>
      </button>
      <button
        className="wc wc-x"
        aria-label="Close window"
        title="Close"
        onClick={() => {
          flushTabs(); // the open tabs are saved before the window goes (no wait for the debounce)
          void getCurrentWindow().close().catch(ignore);
        }}
      >
        <svg width="10" height="10" viewBox="0 0 10 10" aria-hidden="true">
          <path d="M0.5 0.5l9 9M9.5 0.5l-9 9" stroke="currentColor" strokeWidth="1" />
        </svg>
      </button>
    </div>
  );
}
