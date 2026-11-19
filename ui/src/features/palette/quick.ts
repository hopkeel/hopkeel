/** Mirrors `parse_quick` in src-tauri/src/commands/session.rs: `[user@]host[:port]`, `[v6]` brackets, port 1-65535, one `@`. */
export function isQuick(s: string): boolean {
  if (!s || /\s/.test(s)) return false;
  const at = s.split("@");
  if (at.length > 2 || (at.length === 2 && !at[0])) return false;
  const rest = at[at.length - 1] ?? "";
  let host: string | undefined, port: string | undefined;
  if (rest.startsWith("[")) {
    const m = /^\[([^\]]*)\](?::(.*))?$/.exec(rest);
    if (!m) return false;
    [, host, port] = m;
  } else {
    const c = rest.indexOf(":");
    [host, port] = c < 0 ? [rest, undefined] : [rest.slice(0, c), rest.slice(c + 1)];
  }
  if (!host) return false;
  return port === undefined || (/^\d+$/.test(port) && +port >= 1 && +port <= 65535);
}

/** A quick target that is safe to store on the device: valid, and with no `:` in the user part (`user:secret@host` is
 * accepted by the parser as a user name, so it could carry a password). */
export const isStorableQuick = (s: string) => isQuick(s) && !(s.includes("@") && (s.split("@")[0] ?? "").includes(":"));
