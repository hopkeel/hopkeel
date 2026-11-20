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
  expect(s?.disks[0]).toEqual({ mount: "/", pct: 73, totalKb: 959786032, usedKb: 668297276 });
  expect(s?.disks.map((d) => d.mount)).not.toContain("/proc/acpi");
  expect(s?.disks.filter((d) => d.totalKb === 959786032)).toHaveLength(1);
  // One mount for the device mounted twice (/keys, /hostkeys).
  expect(s?.disks.filter((d) => d.totalKb === 960302096)).toHaveLength(1);
  expect(s?.load).toEqual([5.13, 7.67, 7.15]);
});

it("snap images (read-only, always 100%) are not disks to watch (Task L: Ubuntu desktops)", () => {
  const out = `@@mem\nMemTotal: 1000 kB\nMemAvailable: 500 kB\n@@df\nFilesystem 1024-blocks Used Available Capacity Mounted on
/dev/nvme0n1p2 959786032 685796688 225152560 76% /
/dev/loop3 75776 75776 0 100% /snap/core22/1612
/dev/loop5 512 512 0 100% /var/lib/snapd/snap/bare/5
/dev/loop9 1048576 524288 524288 50% /mnt/image\n@@load\n@@ps\n`;
  expect(parseProbe(out)?.disks.map((d) => d.mount)).toEqual(["/", "/mnt/image"]);
});

it("busybox: reads the last top sample, ordered by CPU; only the probe's own lines are dropped", () => {
  const s = parseProbe(busy);
  expect(s?.procs.map((p) => [p.pid, p.cpu, p.cmd])).toEqual([
    [211, 41, "node server.js --port 80"],
    [210, 12, "nginx: worker process"],
    [302, 6, "vim notes.txt"],
    [300, 5, "sh"],
    [301, 4, "top -d 5"],
  ]);
});

it("parses procps output with full command lines: a user's sh, top and vim stay, the probe's lines go", () => {
  const s = parseProbe(procps);
  expect(s?.procs.map((p) => p.cmd)).toEqual([
    "yes",
    "vim notes.txt",
    expect.stringMatching(/^sh -c apt-get/),
    "sh /p.sh",
    "top -d 5",
  ]);
  expect(s?.procs[0]).toEqual({ pid: 130, cpu: 99, cmd: "yes" });
  expect(s?.disks.map((d) => d.mount)).toEqual(["/"]);
});

it("needs both CPU samples: a truncated, one-block output gives no list", () => {
  const one = procps.slice(0, procps.indexOf("top - ", procps.indexOf("top - ") + 1));
  expect(one).toContain("%CPU");
  expect(parseProbe(one)?.procs).toEqual([]);
  expect(parseProbe(one)?.mem.totalKb).toBeGreaterThan(0);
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

it("masks argument values in command lines and escapes remote text (P51, ui-b I3)", () => {
  const odd = busy.replace("node server.js --port 80", "node server.js --password s3cret DB=pg://u:s3cret@h");
  const s = parseProbe(odd);
  expect(s?.procs[0]?.cmd).toBe("node server.js --password •••••••• DB=••••••••");
  expect(JSON.stringify(s)).not.toContain("s3cret");
});
