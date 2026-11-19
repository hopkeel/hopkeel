/** A program title is at most this many characters (code points). */
export const TITLE_MAX = 120;

// The same set as the core's `os_detect::clean`: control characters (Cc), and the bidi, zero-width and
// format characters that could hide or reorder text next to them.
const HIDDEN = /[\p{Cc}­؜᠎​-‏‪-‮⁠-⁤⁦-⁯﻿]/gu;

/** Untrusted title text (OSC 0/2, a process name): hidden characters gone, whitespace collapsed, trimmed, capped. */
export function cleanTitle(raw: string, max = TITLE_MAX): string {
  // Tabs and line breaks separate words: spaces first, so stripping the other controls cannot join them.
  const s = raw
    .replace(/[\t\n\v\f\r]/g, " ")
    .replace(HIDDEN, "")
    .replace(/\s+/g, " ")
    .trim();
  return [...s].slice(0, max).join("").trimEnd();
}

// `user@host` with an optional `:path`, as shell prompts set it.
const USER_AT_HOST = /^[^\s@]+@[^\s@:]+(:.*)?$/;

/** A title that only repeats where the session is: one of `names`, `name:path`, or `user@host[:path]`. */
export function isHostEcho(title: string, names: readonly string[]): boolean {
  const t = title.toLowerCase();
  if (USER_AT_HOST.test(t)) return true;
  const host = t.replace(/:.*$/, "");
  return names.some((n) => n.toLowerCase() === host);
}
