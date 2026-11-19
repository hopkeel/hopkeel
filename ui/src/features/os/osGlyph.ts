// The pure lookup from a detected OS to one of Hopline's own glyphs (OsGlyphs board, approved 2026-11-18).
import type { OsInfoDto } from "../../bindings";

export type OsInfo = OsInfoDto;
/** Family containers, then the non-Linux drawings. `router` is drawn but no lookup reaches it yet. */
export type Shape =
  | "circle"
  | "square"
  | "triangle"
  | "capsule"
  | "diamond"
  | "hexagon"
  | "bsd"
  | "laptop"
  | "window"
  | "router"
  | "unknown";
export type Glyph = { readonly shape: Shape; readonly mono: string | null };

const g = (shape: Shape, mono: string | null = null): Glyph => ({ shape, mono });

const DISTRO: Readonly<Record<string, Glyph>> = {
  debian: g("circle", "D"),
  ubuntu: g("circle", "U"),
  linuxmint: g("circle", "M"),
  pop: g("circle", "P"),
  rhel: g("square", "R"),
  fedora: g("square", "F"),
  rocky: g("square", "Rk"),
  almalinux: g("square", "Al"),
  arch: g("triangle", "A"),
  manjaro: g("triangle", "Mj"),
  sles: g("capsule", "S"),
  alpine: g("diamond", "A"),
  nixos: g("hexagon", "N"),
  freebsd: g("bsd", "F"),
  openbsd: g("bsd", "O"),
};

const FAMILY: Readonly<Record<string, Glyph>> = {
  debian: g("circle", "D"),
  ubuntu: g("circle", "D"),
  rhel: g("square", "R"),
  fedora: g("square", "R"),
  centos: g("square", "R"),
  arch: g("triangle", "A"),
  suse: g("capsule", "S"),
  opensuse: g("capsule", "S"),
};

const own = (o: Readonly<Record<string, Glyph>>, k: string) =>
  Object.prototype.hasOwnProperty.call(o, k) ? o[k] : undefined;

/** os-release ID, else the first known ID_LIKE family, else `uname -s` (the kernel's first word), else unknown. */
export function osGlyph(os: OsInfo | null): Glyph {
  if (!os) return g("unknown");
  const distro = os.id.startsWith("opensuse-") ? g("capsule", "S") : own(DISTRO, os.id);
  if (distro) return distro;
  for (const like of os.id_like) {
    const f = own(FAMILY, like);
    if (f) return f;
  }
  const sys = os.kernel?.split(" ")[0] ?? "";
  if (sys === "Linux") return g("hexagon");
  if (sys === "Darwin") return g("laptop");
  if (sys === "FreeBSD") return g("bsd", "F");
  if (sys === "OpenBSD") return g("bsd", "O");
  if (["MINGW", "MSYS", "CYGWIN", "Windows_NT"].some((w) => sys.includes(w))) return g("window");
  return g("unknown");
}

/** Display name: PRETTY_NAME (or NAME VERSION_ID, folded in by the core), else `uname -sr`, else the id. */
export const osName = (os: OsInfo) => os.pretty || os.kernel || os.id || "Unknown OS";
