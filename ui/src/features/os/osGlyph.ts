// The pure lookup from a detected OS to its official mark (marks.ts), or to one of Hopkeel's own glyphs where the
// pinned release has none (Windows) and for network gear and unknown.
import type { OsInfoDto } from "../../bindings";
import type { MarkKey } from "./marks";

export type OsInfo = OsInfoDto;
/** `mark` is an official mark; the rest are Hopkeel's own fallbacks (`desktop`: a remote desktop session tab). `router` is drawn but no lookup reaches it yet. */
export type Shape = "mark" | "window" | "router" | "desktop" | "unknown";
export type Glyph = { readonly shape: Shape; readonly mark: MarkKey | null };

const m = (mark: MarkKey): Glyph => ({ shape: "mark", mark });
const g = (shape: Exclude<Shape, "mark">): Glyph => ({ shape, mark: null });

const DISTRO: Readonly<Record<string, Glyph>> = {
  debian: m("debian"),
  ubuntu: m("ubuntu"),
  linuxmint: m("linuxmint"),
  pop: m("pop"),
  rhel: m("rhel"),
  fedora: m("fedora"),
  rocky: m("rocky"),
  almalinux: m("almalinux"),
  arch: m("arch"),
  manjaro: m("manjaro"),
  sles: m("suse"),
  alpine: m("alpine"),
  nixos: m("nixos"),
  freebsd: m("freebsd"),
  openbsd: m("openbsd"),
};

const FAMILY: Readonly<Record<string, Glyph>> = {
  debian: m("debian"),
  ubuntu: m("debian"),
  rhel: m("rhel"),
  fedora: m("rhel"),
  centos: m("rhel"),
  arch: m("arch"),
  suse: m("suse"),
  opensuse: m("suse"),
};

const own = (o: Readonly<Record<string, Glyph>>, k: string) =>
  Object.prototype.hasOwnProperty.call(o, k) ? o[k] : undefined;

/** os-release ID, else the first known ID_LIKE family, else `uname -s` (the kernel's first word), else unknown. */
export function osGlyph(os: OsInfo | null): Glyph {
  if (!os) return g("unknown");
  const distro = os.id.startsWith("opensuse-") ? m("opensuse") : own(DISTRO, os.id);
  if (distro) return distro;
  for (const like of os.id_like) {
    const f = own(FAMILY, like);
    if (f) return f;
  }
  const sys = os.kernel?.split(" ")[0] ?? "";
  if (sys === "Linux") return m("linux");
  if (sys === "Darwin") return m("apple");
  if (sys === "FreeBSD") return m("freebsd");
  if (sys === "OpenBSD") return m("openbsd");
  if (["MINGW", "MSYS", "CYGWIN", "Windows_NT"].some((w) => sys.includes(w))) return g("window");
  return g("unknown");
}

/** Display name: PRETTY_NAME (or NAME VERSION_ID, folded in by the core), else `uname -sr`, else the id. */
export const osName = (os: OsInfo) => os.pretty || os.kernel || os.id || "Unknown OS";
