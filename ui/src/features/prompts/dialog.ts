/** Focus is trapped and the rest of the window is hidden from assistive tech, but `true` would also add a full-window
 * backdrop over the title bar (frame drag, window buttons); `.dlg-overlay` starts below it and blocks the panels instead. */
export const DIALOG_MODAL = "trap-focus";
/** Selects an open dialog; the title bar goes inert while one matches (app.css keys on the same attributes). */
export const OPEN_DIALOG = '[role="dialog"][data-open]';
