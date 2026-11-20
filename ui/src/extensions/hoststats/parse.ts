import { maskArgs, remoteText } from "../../app/remoteText";

export type Disk = { mount: string; pct: number; totalKb: number; usedKb: number };
export type Proc = { pid: number; cpu: number; cmd: string };
export type HostStats = {
  disks: Disk[];
  mem: { totalKb: number; usedKb: number; pct: number };
  load: [number, number, number] | null;
  procs: Proc[];
};

/** Mounts that are never a disk to watch: kernel and runtime filesystems, and snap packages (read-only images,
 * always 100%, under /snap or /var/lib/snapd/snap). */
const PSEUDO = /^\/(proc|sys|dev|run|snap|var\/lib\/snapd\/snap)(\/|$)/;

const ORDER = ["mem", "df", "load", "ps"];
/** Each marker opens its section once, in this order; a later repeat (or one out of order) is just a line of
 * the section it appears in, so remote text cannot replace an earlier section. */
const sections = (out: string) => {
  const by: Record<string, string[]> = {};
  let cur: string[] | null = null;
  let next = 0;
  for (const line of out.split("\n")) {
    const m = /^@@(\w+)\s*$/.exec(line);
    if (m?.[1] && m[1] === ORDER[next]) {
      cur = by[m[1]] = [];
      next++;
    } else cur?.push(line.trimEnd());
  }
  return by;
};

const memory = (lines: string[]) => {
  const kb = (k: string) => {
    const m = lines.map((l) => new RegExp(`^${k}:\\s+(\\d+)`).exec(l)).find(Boolean);
    return m?.[1] ? Number(m[1]) : null;
  };
  const total = kb("MemTotal");
  if (!total) return null;
  // MemAvailable is missing on kernels before 3.14; free + buffers + cache is the old estimate.
  const avail = kb("MemAvailable") ?? (kb("MemFree") ?? 0) + (kb("Buffers") ?? 0) + (kb("Cached") ?? 0);
  const usedKb = Math.max(0, total - avail);
  return { totalKb: total, usedKb, pct: Math.round((usedKb / total) * 100) };
};

/** `df -kP` rows: pseudo mounts and empty filesystems dropped; a real device mounted several times kept once
 * (shortest mount); and, inside a container, the host disk's bind mounts (a device with the overlay root's size
 * and about its use: the two are read a moment apart) dropped. Two distinct devices with equal size and use both stay. Fullest first. */
const disks = (lines: string[]): Disk[] => {
  const seen = new Map<string, Disk & { dev: string }>();
  for (const l of lines) {
    const m = /^(\S+)\s+(\d+)\s+(\d+)\s+\d+\s+(\d+)%\s+(\/.*)$/.exec(l);
    if (!m) continue;
    const dev = m[1] ?? "";
    const d = { dev, mount: m[5] ?? "", pct: Number(m[4]), totalKb: Number(m[2]), usedKb: Number(m[3]) };
    if (!d.totalKb || PSEUDO.test(d.mount)) continue;
    // Only a real device name identifies a disk; "tmpfs" or "overlay" says nothing about which one.
    const key = dev.startsWith("/") ? dev : `${dev}|${d.mount}`;
    const was = seen.get(key);
    if (!was || d.mount.length < was.mount.length) seen.set(key, d);
  }
  const all = [...seen.values()];
  const roots = all.filter((d) => d.dev === "overlay");
  return all
    .filter(
      (d) =>
        d.dev === "overlay" ||
        !roots.some((r) => r.totalKb === d.totalKb && Math.abs(r.usedKb - d.usedKb) <= r.totalKb / 100),
    )
    .map(({ dev: _dev, ...d }) => ({ ...d, mount: remoteText(d.mount) }))
    .sort((a, b) => b.pct - a.pct);
};

/** The probe's own command lines, and nothing else: the `sh -c` whose script holds the `@@mem` marker (possibly behind
 * a wrapper shell) and `top` with exactly the probe's flags. A user's own `sh`, `top` or `vim` stay. */
const OWN = /^(\S*\/)?\w*sh -c .*echo @@mem; |^top -b -n 2 -d 1( -c -w 512)?$/;
const HEADER = /^\s*PID\b.*%CPU/;

/** The second `PID … %CPU … COMMAND` block of `top` (CPU use over the probe's one second, busybox and procps alike):
 * columns come from the header. The first block is since boot on procps, so a probe with fewer than two blocks
 * (cut off) gives no list; so does all-zero CPU, which cannot be ordered. */
const processes = (lines: string[]): Proc[] => {
  const heads = lines.flatMap((l, i) => (HEADER.test(l) ? [i] : []));
  const h = heads[1];
  if (heads.length !== 2 || h === undefined) return [];
  const cols = (lines[h] ?? "").trim().split(/\s+/);
  const ci = cols.indexOf("%CPU");
  const out: Proc[] = [];
  for (const l of lines.slice(h + 1)) {
    const f = l.trim().split(/\s+/);
    const pid = Number(f[0]);
    const cpu = parseFloat(f[ci] ?? "");
    const cmd = f.slice(cols.length - 1).join(" ");
    if (!Number.isInteger(pid) || Number.isNaN(cpu) || OWN.test(cmd)) continue;
    // Ruling P51: arguments masked like Docker's; the probe filter above saw the raw line.
    out.push({ pid, cpu, cmd: remoteText(maskArgs(cmd.split(" ")).join(" ")) });
  }
  return out.some((p) => p.cpu > 0) ? out.sort((a, b) => b.cpu - a.cpu).slice(0, 5) : [];
};

/** The probe's output as numbers, or null when it is not Linux (no /proc/meminfo) or not a probe's output at all. */
export function parseProbe(stdout: string): HostStats | null {
  const s = sections(stdout);
  const mem = memory(s.mem ?? []);
  if (!mem) return null;
  const l = (s.load?.[0] ?? "").split(/\s+/).slice(0, 3).map(Number);
  const load = l.length === 3 && l.every(Number.isFinite) ? (l as [number, number, number]) : null;
  return { disks: disks(s.df ?? []), mem, load, procs: processes(s.ps ?? []) };
}
