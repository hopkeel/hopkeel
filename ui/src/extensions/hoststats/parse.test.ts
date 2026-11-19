import { expect, it } from "vitest";
import busybox from "./fixtures/busybox.txt?raw";
import procps from "./fixtures/procps.txt?raw";
import { parseProbe } from "./parse";

it("parses busybox df and meminfo", () => {
  const s = parseProbe(busybox);
  expect(s?.mem).toMatchObject({ totalKb: 61486708 });
  expect(s?.mem.pct).toBeGreaterThan(0);
  // Pseudo mounts and repeated bind mounts are dropped; the fullest comes first.
  expect(s?.disks[0]).toEqual({ mount: "/", pct: 73, totalKb: 959786032, usedKb: 668424088 });
  expect(s?.disks.map((d) => d.mount)).not.toContain("/proc/acpi");
  expect(s?.disks.filter((d) => d.totalKb === 959786032)).toHaveLength(1);
  expect(s?.load).toEqual([9.69, 10.06, 6.97]);
  // busybox top: header-driven columns, the command keeps its spaces.
  expect(s?.procs[0]).toMatchObject({ pid: 1, cpu: 0 });
  expect(s?.procs[0]?.cmd).toContain("sshd.pam: /usr/sbin/sshd.pam -D");
});

it("parses procps output", () => {
  const s = parseProbe(procps);
  expect(s?.procs.slice(0, 3)).toEqual([
    { pid: 3066724, cpu: 303, cmd: "tk" },
    { pid: 3852565, cpu: 85.2, cmd: "traders-x-serve" },
    { pid: 2394175, cpu: 16.5, cmd: "tradingview" },
  ]);
  expect(s?.disks.map((d) => d.mount)).toEqual(["/", "/data", "/boot/efi"]);
});

it("is null when the host has no /proc/meminfo or the output is not a probe", () => {
  expect(
    parseProbe("@@mem\n@@df\nFilesystem 1024-blocks Used Available Capacity Mounted on\n@@load\n@@ps\n"),
  ).toBeNull();
  expect(parseProbe("sh: not found")).toBeNull();
});
