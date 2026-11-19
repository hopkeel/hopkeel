import { setWhere } from "../extensions/prefs";
import { DOCKER } from "../extensions/docker";
import { defineExtension } from "../extensions/registry";

/** The Extensions and Cards boards: the real Docker manifest (board "where") and a stand-in Host Stats (board version). */
export function defineBoardExtensions() {
  const every = (choices: [string, string][], d: string) => ({
    key: "every",
    label: "Refresh every",
    kind: "select" as const,
    choices: choices.map(([value, label]) => ({ value, label })),
    default: d,
  });
  defineExtension(DOCKER);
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
