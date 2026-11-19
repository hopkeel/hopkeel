import { expect, it } from "vitest";
import busy from "./fixtures/busybox-busy.txt?raw";
import idle from "./fixtures/busybox.txt?raw";
import procps from "./fixtures/procps.txt?raw";
import { parseProbe } from "./parse";

it("parses busybox df and meminfo", () => {
  const s = parseProbe(busy);
  expect(s?.mem).toMatchObject({ totalKb: 61486708 });
  expect(s?.mem.pct).toBeGreaterThan(0);
  // Pseudo mounts and the host disk's bind mounts (same size and use as the overlay root) are dropped.
  expect(s?.disks[0]).toEqual({ mount: "/", pct: 73, totalKb: 959786032, usedKb: 668198468 });
  expect(s?.disks.map((d) => d.mount)).not.toContain("/proc/acpi");
  expect(s?.disks.filter((d) => d.totalKb === 959786032)).toHaveLength(1);
  // One mount for the device mounted twice (/keys, /hostkeys).
  expect(s?.disks.filter((d) => d.totalKb === 960302096)).toHaveLength(1);
  expect(s?.load).toEqual([1.14, 5.04, 6.1]);
});

it("busybox: reads the last top sample, ordered by CPU, without the probe's own processes", () => {
  const s = parseProbe(busy);
  expect(s?.procs.map((p) => [p.pid, p.cpu])).toEqual([
    [211, 41],
    [210, 12],
    [1, 0],
  ]);
  expect(s?.procs[0]?.cmd).toBe("node server.js --port 80");
  expect(s?.procs.some((p) => /^(sh -c|top|head)/.test(p.cmd))).toBe(false);
});

it("parses procps output (last sample, probe's sh/top/head excluded)", () => {
  const s = parseProbe(procps);
  expect(s?.procs.map((p) => p.cmd).slice(0, 4)).toEqual(["worker+", "editor", "indicat+", "netbird"]);
  expect(s?.procs[0]).toEqual({ pid: 3852565, cpu: 188.2, cmd: "worker+" });
  expect(s?.procs.map((p) => p.cmd)).not.toContain("top");
  expect(s?.procs.map((p) => p.cmd)).not.toContain("sh");
  expect(s?.procs.map((p) => p.cmd)).not.toContain("head");
  expect(s?.procs).toHaveLength(5);
  expect(s?.disks.map((d) => d.mount)).toEqual(["/", "/data", "/boot/efi"]);
});

it("an idle host gives no process list (CPU order not available)", () => {
  expect(parseProbe(idle)?.procs).toEqual([]);
});

it("is null when the host has no /proc/meminfo or the output is not a probe", () => {
  expect(
    parseProbe("@@mem\n@@df\nFilesystem 1024-blocks Used Available Capacity Mounted on\n@@load\n@@ps\n"),
  ).toBeNull();
  expect(parseProbe("sh: not found")).toBeNull();
});

it("accepts each marker once, in order: a repeated @@mem inside df output changes nothing", () => {
  const out = [
    "@@mem",
    "MemTotal: 1000 kB",
    "MemAvailable: 500 kB",
    "@@df",
    "@@mem",
    "MemTotal: 9 kB",
    "@@load",
    "@@ps",
  ];
  expect(parseProbe(out.join("\n"))?.mem).toEqual({ totalKb: 1000, usedKb: 500, pct: 50 });
  // A marker out of order is a line of the section it is in: this @@load never opens, so the load is not read.
  expect(parseProbe("@@mem\nMemTotal: 10 kB\n@@load\n1 2 3\n")?.load).toBeNull();
});

it("two distinct devices with the same size and use are both shown", () => {
  const df = [
    "Filesystem 1024-blocks Used Available Capacity Mounted on",
    "/dev/sda1 1000 500 500 50% /a",
    "/dev/sdb1 1000 500 500 50% /b",
    "tmpfs 1000 500 500 50% /c",
    "tmpfs 1000 500 500 50% /d",
    "overlay 2000 900 1100 45% /",
    "/dev/sdc1 2000 900 1100 45% /etc/hosts",
  ];
  const s = parseProbe(["@@mem", "MemTotal: 10 kB", "@@df", ...df, "@@load", "@@ps"].join("\n"));
  expect(s?.disks.map((d) => d.mount).sort()).toEqual(["/", "/a", "/b", "/c", "/d"]);
});
