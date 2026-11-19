export type Disk = { mount: string; pct: number; totalKb: number; usedKb: number };
export type Proc = { pid: number; cpu: number; cmd: string };
export type HostStats = {
  disks: Disk[];
  mem: { totalKb: number; usedKb: number; pct: number };
  load: [number, number, number] | null;
  procs: Proc[];
};

/** Mounts that are never a disk to watch: kernel and runtime filesystems. */
const PSEUDO = /^\/(proc|sys|dev|run)(\/|$)/;

const sections = (out: string) => {
  const by: Record<string, string[]> = {};
  let cur: string[] | null = null;
  for (const line of out.split("\n")) {
    const m = /^@@(\w+)\s*$/.exec(line);
    if (m?.[1]) cur = by[m[1]] = [];
    else cur?.push(line.trimEnd());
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

/** `df -kP` rows: pseudo mounts and empty filesystems dropped, a disk mounted many times (same size and use) kept once
 * (shortest mount), fullest first. A mount with a space in its name keeps it (the mount is the rest of the row). */
const disks = (lines: string[]): Disk[] => {
  const seen = new Map<string, Disk>();
  for (const l of lines) {
    const m = /^(\S+)\s+(\d+)\s+(\d+)\s+\d+\s+(\d+)%\s+(\/.*)$/.exec(l);
    if (!m) continue;
    const d = { mount: m[5] ?? "", pct: Number(m[4]), totalKb: Number(m[2]), usedKb: Number(m[3]) };
    if (!d.totalKb || PSEUDO.test(d.mount)) continue;
    const key = `${d.totalKb}|${d.usedKb}`; // docker shows the same disk under other device names
    const was = seen.get(key);
    if (!was || d.mount.length < was.mount.length) seen.set(key, d);
  }
  return [...seen.values()].sort((a, b) => b.pct - a.pct);
};

/** procps `ps` (PID %CPU %MEM COMMAND) and busybox `top` (… %CPU COMMAND) both: columns come from the header. */
const processes = (lines: string[]): Proc[] => {
  const h = lines.findIndex((l) => /^\s*PID\b/.test(l) && l.includes("%CPU"));
  if (h < 0) return [];
  const cols = (lines[h] ?? "").trim().split(/\s+/);
  const ci = cols.indexOf("%CPU");
  const out: Proc[] = [];
  for (const l of lines.slice(h + 1)) {
    const f = l.trim().split(/\s+/);
    const pid = Number(f[0]);
    const cpu = parseFloat(f[ci] ?? "");
    if (!Number.isInteger(pid) || Number.isNaN(cpu)) continue;
    out.push({ pid, cpu, cmd: f.slice(cols.length - 1).join(" ") });
  }
  return out.sort((a, b) => b.cpu - a.cpu).slice(0, 5);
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
