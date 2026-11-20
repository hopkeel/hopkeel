// Auto-seal on paste and Source→Table (P94): a name that reads like a secret, or a URL carrying credentials.
const WORDS = new Set([
  "PASSWORD",
  "PASSWD",
  "PWD",
  "SECRET",
  "TOKEN",
  "KEY",
  "APIKEY",
  "PRIVATE",
  "CREDENTIAL",
  "CREDENTIALS",
  "AUTH",
]);
// Long words also count at the end of a part (PGPASSWORD, GHTOKEN); short ones (KEY, PWD, AUTH) only as a whole
// part, so KEYBOARD_LAYOUT and AUTHOR stay plain.
const SUFFIXES = ["PASSWORD", "PASSWD", "SECRET", "TOKEN"];
// user:pass@ (the user may be empty: redis://:pw@) right after a scheme or at the start, before any path.
const CREDS = /(^|:\/\/)[^\s/@:]*:[^\s/@]*@/;

export function looksSecret(name: string, value: string): boolean {
  const n = name.toUpperCase();
  if (n.split("_").some((p) => WORDS.has(p) || SUFFIXES.some((w) => p.endsWith(w)))) return true;
  return /_(DSN|URL|URI)$/.test(n) && CREDS.test(value);
}
