import { describe, expect, it } from "vitest";
import type { MarkKey } from "./marks";
import { osGlyph, osName, type OsInfo } from "./osGlyph";

const os = (p: Partial<OsInfo>): OsInfo => ({ id: "", id_like: [], pretty: "", kernel: null, arch: null, ...p });

const M = (mark: MarkKey) => ({ shape: "mark", mark });
const F = (shape: string) => ({ shape, mark: null });

describe("osGlyph", () => {
  it.each([
    ["debian", "debian"],
    ["ubuntu", "ubuntu"],
    ["linuxmint", "linuxmint"],
    ["pop", "pop"],
    ["rhel", "rhel"],
    ["fedora", "fedora"],
    ["rocky", "rocky"],
    ["almalinux", "almalinux"],
    ["arch", "arch"],
    ["manjaro", "manjaro"],
    ["opensuse-leap", "opensuse"],
    ["opensuse-tumbleweed", "opensuse"],
    ["sles", "suse"],
    ["alpine", "alpine"],
    ["nixos", "nixos"],
    ["freebsd", "freebsd"],
    ["openbsd", "openbsd"],
  ] as const)("os-release ID %s gives its distro mark", (id, mark) => {
    expect(osGlyph(os({ id, kernel: "Linux 6.8" }))).toEqual(M(mark));
  });

  it("an unknown ID falls back to the first known ID_LIKE family", () => {
    expect(osGlyph(os({ id: "kali", id_like: ["debian"] }))).toEqual(M("debian"));
    expect(osGlyph(os({ id: "elementary", id_like: ["ubuntu", "debian"] }))).toEqual(M("debian"));
    expect(osGlyph(os({ id: "ol", id_like: ["fedora"] }))).toEqual(M("rhel"));
    expect(osGlyph(os({ id: "centos", id_like: ["rhel", "fedora"] }))).toEqual(M("rhel"));
    expect(osGlyph(os({ id: "amzn", id_like: ["centos", "rhel", "fedora"] }))).toEqual(M("rhel"));
    expect(osGlyph(os({ id: "endeavouros", id_like: ["arch"] }))).toEqual(M("arch"));
    expect(osGlyph(os({ id: "sle-micro", id_like: ["suse"] }))).toEqual(M("suse"));
    // Unknown entries are skipped until a known one.
    expect(osGlyph(os({ id: "x", id_like: ["weird", "opensuse"] }))).toEqual(M("suse"));
  });

  it("then uname: Linux is the generic Tux mark", () => {
    expect(osGlyph(os({ id: "buildroot", kernel: "Linux 5.10.0" }))).toEqual(M("linux"));
    expect(osGlyph(os({ kernel: "Linux 4.14.180" }))).toEqual(M("linux"));
    expect(osGlyph(os({ id: "x", id_like: ["nope"], kernel: "Linux" }))).toEqual(M("linux"));
  });

  it("then uname for the rest; Windows has no mark in the pinned release and keeps Hopkeel's window", () => {
    expect(osGlyph(os({ kernel: "Darwin 23.5.0" }))).toEqual(M("apple"));
    expect(osGlyph(os({ kernel: "FreeBSD 14.1-RELEASE" }))).toEqual(M("freebsd"));
    expect(osGlyph(os({ kernel: "OpenBSD 7.5" }))).toEqual(M("openbsd"));
    for (const k of ["MINGW64_NT-10.0-19045 3.4.10", "MSYS_NT-10.0 3.5", "CYGWIN_NT-10.0 3.5.3", "Windows_NT 10.0"])
      expect(osGlyph(os({ kernel: k }))).toEqual(F("window"));
  });

  it("otherwise unknown", () => {
    expect(osGlyph(os({}))).toEqual(F("unknown"));
    expect(osGlyph(os({ kernel: "SunOS 5.11" }))).toEqual(F("unknown"));
    expect(osGlyph(null)).toEqual(F("unknown"));
  });
});

it("osName: pretty name, else kernel, else id", () => {
  expect(osName(os({ pretty: "Ubuntu 24.04 LTS", kernel: "Linux 6.8" }))).toBe("Ubuntu 24.04 LTS");
  expect(osName(os({ kernel: "Darwin 23.5.0" }))).toBe("Darwin 23.5.0");
  expect(osName(os({ id: "foo" }))).toBe("foo");
  expect(osName(os({}))).toBe("Unknown OS");
});
