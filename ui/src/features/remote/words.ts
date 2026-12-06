import type { GuacConnection, GuacServer } from "../../bindings";

// How remote desktop protocols read in the app: the word on a connection row, and the longer label in the hover
// card and the session's bar.
const WORD: Readonly<Record<string, string>> = { rdp: "RDP", vnc: "VNC", ssh: "SSH" };

/** "RDP", "VNC", "SSH", or the server's own word in capitals. */
export const protocolWord = (p: string) => WORD[p] ?? p.toUpperCase();

/** As the word, but SSH through the server says so: it renders as a remote display, not one of the app's terminals. */
export const protocolLabel = (p: string) => (p === "ssh" ? "SSH via Guacamole" : protocolWord(p));

/** A connection's type in words: what its icon means, and its Type cell. */
export function typeWords(c: Pick<GuacConnection, "protocol" | "pool">): string {
  if (c.pool) return "Pool: opens any free machine";
  if (c.protocol === "ssh") return "Terminal (SSH)";
  if (c.protocol === "rdp" || c.protocol === "vnc") return `Remote desktop (${protocolWord(c.protocol)})`;
  return protocolWord(c.protocol);
}

/** The server's clipboard mode in words, for the details card. The one place that reads the field: G7 replaces
 * `share_clipboard` with a four-way `clipboard`. */
export const clipboardWords = (s: Pick<GuacServer, "share_clipboard">) => (s.share_clipboard ? "Both ways" : "Off");

/** A server address's host name, or the address as typed when it doesn't parse. */
export function hostOf(url: string): string {
  try {
    return new URL(url.trim()).hostname || url.trim();
  } catch {
    return url.trim();
  }
}
