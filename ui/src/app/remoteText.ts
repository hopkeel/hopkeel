/** Bidi overrides and isolates, zero-width and other invisible characters: they reorder or hide text. U+FEFF
 * (BOM), U+2028/2029 (line and paragraph separators), U+061C (Arabic letter mark) and U+00AD (soft hyphen)
 * are escaped too, so two names that differ only by one never look the same. */
const hidden = (c: number) =>
  (c >= 0x200b && c <= 0x200f) ||
  (c >= 0x202a && c <= 0x202e) ||
  (c >= 0x2066 && c <= 0x2069) ||
  c === 0xfeff ||
  c === 0x2028 ||
  c === 0x2029 ||
  c === 0x061c ||
  c === 0x00ad;

/** Remote text made safe to show and copy: CRLF becomes LF; every other control character (escape sequences
 * included) shows as a visible `\xNN`, and bidi and invisible characters as `\uNNNN`, instead of acting on
 * a terminal it is pasted into or reordering what is shown. */
export function visible(text: string): string {
  let out = "";
  for (const ch of text.replace(/\r\n/g, "\n")) {
    const c = ch.charCodeAt(0);
    const control = (c < 0x20 && c !== 0x09 && c !== 0x0a) || (c >= 0x7f && c <= 0x9f);
    out += control ? `\\x${c.toString(16).padStart(2, "0")}` : hidden(c) ? `\\u${c.toString(16).padStart(4, "0")}` : ch;
  }
  return out;
}

const ESC = "\u001b";
const CSI8 = "\u009b";
/** CSI (`ESC [` or 8-bit CSI … final byte), OSC (`ESC ]` … BEL or ST) and two-byte `ESC x` sequences. */
const ANSI = new RegExp(
  `(?:${ESC}\\[|${CSI8})[0-?]*[ -/]*[@-~]|${ESC}\\][^\\u0007${ESC}]*(?:\\u0007|${ESC}\\\\)|${ESC}[@-Z\\\\-_]`,
  "g",
);

/** Remote text for display (Docker, Host Stats, tunnel errors, file names): terminal escape sequences are
 * dropped (colour codes in logs), then `visible` shows whatever control or invisible character is left. Show
 * this; keep the raw string for operations. */
export const remoteText = (text: string): string => visible(text.replace(ANSI, ""));

export const MASK = "••••••••";
const SECRET_FLAG = /pass|secret|token|key/i;

/** Rulings P50/P51, the same rule as the backend's `mask_args` (shared cases in `mask-cases.json`): every
 * `=`-assignment value, and the word after a flag whose name holds pass, secret, token or key, is masked. */
export function maskArgs(words: readonly string[]): string[] {
  let hide = false;
  // A word holding whitespace (shell form: `sh -c "app --password x"`) is masked token by token, spacing kept.
  return words.map((w) =>
    w
      .split(/(?<=\s)/)
      .map((t) => {
        const core = t.trimEnd();
        if (!core) return t;
        const i = core.indexOf("=");
        const out = hide ? MASK : i >= 0 ? `${core.slice(0, i)}=${MASK}` : core;
        hide = core.startsWith("-") && i < 0 && SECRET_FLAG.test(core);
        return out + t.slice(core.length);
      })
      .join(""),
  );
}
