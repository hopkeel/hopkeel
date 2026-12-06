// A remote desktop tab's keyboard capture and full screen (M3b G7): the OS-level grab is held only while the display
// has focus, captures the keyboard, is connected, on screen and (outside full screen) under the pointer; full screen
// ends with the session, the tab or the view.
import { useEffect, useState } from "react";
import { exitFullscreen, grabKeyboard, onWindowFullscreenEnd } from "./fullscreen";
import { captureOf, useRemoteTabs } from "./tabState";

/** Whether the pointer is over the window. On X11 a keyboard grab hides the window's focus loss (GDK ignores focus
 * changes made while grabbed), so leaving the window with the pointer is what lets go of it there. */
function usePointerInWindow() {
  const [inside, setInside] = useState(true);
  useEffect(() => {
    const root = document.documentElement;
    const leave = () => setInside(false);
    const enter = () => setInside(true);
    root.addEventListener("mouseleave", leave);
    root.addEventListener("mouseenter", enter);
    return () => {
      root.removeEventListener("mouseleave", leave);
      root.removeEventListener("mouseenter", enter);
    };
  }, []);
  return inside;
}

export function useCapture(id: string, up: boolean, visible: boolean) {
  const capture = useRemoteTabs((s) => captureOf(s, id));
  const full = useRemoteTabs((s) => s.fullscreen === id);
  const [focused, setFocused] = useState(false);
  const inWindow = usePointerInWindow();
  const captured = focused && capture && up;
  const grab = captured && visible && (full || inWindow);

  useEffect(() => {
    if (!grab) return;
    grabKeyboard(true);
    return () => grabKeyboard(false);
  }, [grab]);
  // Disconnected, or the tab left the screen: out of full screen. Unmounting (closed, locked) too.
  useEffect(() => {
    if (full && (!up || !visible)) exitFullscreen(id);
  }, [full, up, visible, id]);
  useEffect(() => () => exitFullscreen(id), [id]);
  // The window left OS full screen from outside (the window manager's own keys): out of ours too (G7 review M6).
  useEffect(() => {
    if (!full) return;
    return onWindowFullscreenEnd(() => exitFullscreen(id));
  }, [full, id]);

  return {
    /** Keys typed now go to the desktop. */
    captured,
    full,
    onFocus: () => setFocused(true),
    onBlur: () => setFocused(false),
  };
}
