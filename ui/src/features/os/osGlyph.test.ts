import { describe, expect, it } from "vitest";
import { osGlyph, osName, type OsInfo } from "./osGlyph";

const os = (p: Partial<OsInfo>): OsInfo => ({ id: "", id_like: [], pretty: "", kernel: null, arch: null, ...p });

describe("osGlyph", () => {
  it.each([
    ["debian", "circle", "D"],
    ["ubuntu", "circle", "U"],
    ["linuxmint", "circle", "M"],
    ["pop", "circle", "P"],
    ["rhel", "square", "R"],
    ["fedora", "square", "F"],
    ["rocky", "square", "Rk"],
    ["almalinux", "square", "Al"],
    ["arch", "triangle", "A"],
    ["manjaro", "triangle", "Mj"],
    ["opensuse-leap", "capsule", "S"],
    ["opensuse-tumbleweed", "capsule", "S"],
    ["sles", "capsule", "S"],
    ["alpine", "diamond", "A"],
    ["nixos", "hexagon", "N"],
    ["freebsd", "bsd", "F"],
    ["openbsd", "bsd", "O"],
  ])("os-release ID %s gives its distro glyph", (id, shape, mono) => {
    expect(osGlyph(os({ id, kernel: "Linux 6.8" }))).toEqual({ shape, mono });
  });

  it("an unknown ID falls back to the first known ID_LIKE family", () => {
    expect(osGlyph(os({ id: "kali", id_like: ["debian"] }))).toEqual({ shape: "circle", mono: "D" });
    expect(osGlyph(os({ id: "elementary", id_like: ["ubuntu", "debian"] }))).toEqual({ shape: "circle", mono: "D" });
    expect(osGlyph(os({ id: "ol", id_like: ["fedora"] }))).toEqual({ shape: "square", mono: "R" });
    expect(osGlyph(os({ id: "centos", id_like: ["rhel", "fedora"] }))).toEqual({ shape: "square", mono: "R" });
    expect(osGlyph(os({ id: "amzn", id_like: ["centos", "rhel", "fedora"] }))).toEqual({ shape: "square", mono: "R" });
    expect(osGlyph(os({ id: "endeavouros", id_like: ["arch"] }))).toEqual({ shape: "triangle", mono: "A" });
    expect(osGlyph(os({ id: "sle-micro", id_like: ["suse"] }))).toEqual({ shape: "capsule", mono: "S" });
    // Unknown entries are skipped until a known one.
    expect(osGlyph(os({ id: "x", id_like: ["weird", "opensuse"] }))).toEqual({ shape: "capsule", mono: "S" });
  });

  it("then uname: Linux is the generic hexagon", () => {
    expect(osGlyph(os({ id: "buildroot", kernel: "Linux 5.10.0" }))).toEqual({ shape: "hexagon", mono: null });
    expect(osGlyph(os({ kernel: "Linux 4.14.180" }))).toEqual({ shape: "hexagon", mono: null });
    expect(osGlyph(os({ id: "x", id_like: ["nope"], kernel: "Linux" }))).toEqual({ shape: "hexagon", mono: null });
  });

  it("then uname for the rest", () => {
    expect(osGlyph(os({ kernel: "Darwin 23.5.0" }))).toEqual({ shape: "laptop", mono: null });
    expect(osGlyph(os({ kernel: "FreeBSD 14.1-RELEASE" }))).toEqual({ shape: "bsd", mono: "F" });
    expect(osGlyph(os({ kernel: "OpenBSD 7.5" }))).toEqual({ shape: "bsd", mono: "O" });
    for (const k of ["MINGW64_NT-10.0-19045 3.4.10", "MSYS_NT-10.0 3.5", "CYGWIN_NT-10.0 3.5.3", "Windows_NT 10.0"])
      expect(osGlyph(os({ kernel: k }))).toEqual({ shape: "window", mono: null });
  });

  it("otherwise unknown", () => {
    expect(osGlyph(os({}))).toEqual({ shape: "unknown", mono: null });
    expect(osGlyph(os({ kernel: "SunOS 5.11" }))).toEqual({ shape: "unknown", mono: null });
    expect(osGlyph(null)).toEqual({ shape: "unknown", mono: null });
  });
});

it("osName: pretty name, else kernel, else id", () => {
  expect(osName(os({ pretty: "Ubuntu 24.04 LTS", kernel: "Linux 6.8" }))).toBe("Ubuntu 24.04 LTS");
  expect(osName(os({ kernel: "Darwin 23.5.0" }))).toBe("Darwin 23.5.0");
  expect(osName(os({ id: "foo" }))).toBe("foo");
  expect(osName(os({}))).toBe("Unknown OS");
});
