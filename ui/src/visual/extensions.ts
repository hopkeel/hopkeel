import { setWhere } from "../extensions/prefs";
import { defineExtension } from "../extensions/registry";

/** Stand-in extensions for the Extensions and Cards boards (harness only; Tasks 15–16 add the real ones). */
export function defineBoardExtensions() {
  const every = (choices: [string, string][], d: string) => ({
    key: "every",
    label: "Refresh every",
    kind: "select" as const,
    choices: choices.map(([value, label]) => ({ value, label })),
    default: d,
  });
  defineExtension({
    id: "docker",
    name: "Docker",
    version: "1.2.0",
    publisher: "Hopline",
    blurb: "Compose projects, containers, logs, clean up",
    permissions: [
      "Runs docker commands on the host over your SSH session",
      "Reads container logs and environment (values hidden until revealed)",
    ],
    options: [
      every(
        [
          ["10", "10 seconds"],
          ["30", "30 seconds"],
          ["60", "1 minute"],
        ],
        "30",
      ),
      { key: "stopped", label: "Stopped containers", kind: "boolean", default: true },
      { key: "preview", label: "Always preview before pruning", kind: "boolean", default: true },
    ],
    sideViews: [{ id: "containers", title: "Docker", order: 20, render: () => "containers" }],
    railCards: [{ id: "containers", title: "Containers", order: 70, render: () => "3 running" }],
  });
  setWhere("docker", { mode: "match", tags: ["docker"], folders: ["prod/"] });
  defineExtension({
    id: "hoststats",
    name: "Host Stats",
    version: "0.9.3",
    publisher: "Hopline",
    blurb: "Disk usage and processes in the rail",
    permissions: ["Runs df, free and ps on the host over your SSH session"],
    options: [
      every(
        [
          ["15", "15 seconds"],
          ["60", "1 minute"],
        ],
        "60",
      ),
      { key: "warn", label: "Warn at disk use", kind: "percent", default: 80, min: 50, max: 99 },
    ],
    railCards: [
      { id: "disk", title: "Disk usage", order: 45, summary: () => "82%", render: () => "/ 82% of 40 GB" },
      { id: "memory", title: "Memory", order: 50, summary: () => "61%", render: () => "4.9 of 8 GB" },
    ],
  });
}
