// How remote desktop protocols read in the app: the word on a connection row, and the longer label in the hover
// card and the session's bar.
const WORD: Readonly<Record<string, string>> = { rdp: "RDP", vnc: "VNC", ssh: "SSH" };

/** "RDP", "VNC", "SSH", or the server's own word in capitals. */
export const protocolWord = (p: string) => WORD[p] ?? p.toUpperCase();

/** As the word, but SSH through the server says so: it renders as a remote display, not one of the app's terminals. */
export const protocolLabel = (p: string) => (p === "ssh" ? "SSH via Guacamole" : protocolWord(p));
