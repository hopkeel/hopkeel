// One host:port field for a tunnel's Listen on / Forward to (Task E, e4). IPv6 goes in brackets.

export type HostPort = { ok: true; host: string; port: number } | { ok: false; error: string };

export const PORT_ERROR = "Port must be 1–65535";

/** `min` 0 lets a listener ask for any free port. The host comes back without brackets. */
export function parseHostPort(text: string, min: 0 | 1): HostPort {
  const t = text.trim();
  let host: string;
  let rest: string;
  if (t.startsWith("[")) {
    const end = t.indexOf("]");
    if (end < 0) return { ok: false, error: "IPv6 in brackets: [::1]:8080" };
    host = t.slice(1, end);
    rest = t.slice(end + 1);
    if (!host) return { ok: false, error: "Enter a host" };
    if (!rest.startsWith(":")) return { ok: false, error: "Add a port: host:port" };
    rest = rest.slice(1);
  } else {
    const at = t.lastIndexOf(":");
    if (at === 0 || t === "") return { ok: false, error: "Enter a host" };
    if (at < 0) return { ok: false, error: "Add a port: host:port" };
    host = t.slice(0, at);
    rest = t.slice(at + 1);
    if (host.includes(":")) return { ok: false, error: "IPv6 in brackets: [::1]:8080" };
  }
  if (/\s/.test(host)) return { ok: false, error: "No spaces in the host" };
  const port = /^\d{1,5}$/.test(rest) ? Number(rest) : -1;
  if (port < min || port > 65535) return { ok: false, error: min === 1 ? PORT_ERROR : `Port must be ${min}–65535` };
  return { ok: true, host, port };
}

export const formatHostPort = (host: string, port: number) =>
  host.includes(":") ? `[${host}]:${port}` : `${host}:${port}`;
