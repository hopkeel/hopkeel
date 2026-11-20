import type { ExtensionManifest } from "../types";
import { diskCard, ID, memoryCard, processesCard, WARN } from "./cards";

export const HOST_STATS: ExtensionManifest = {
  id: ID,
  name: "Host Stats",
  version: "1.0.0",
  publisher: "Hopline",
  blurb: "Disk, memory and top processes of the host, in the rail.",
  permissions: [
    "Runs one read-only command on the host over your SSH session: it reads /proc/meminfo and /proc/loadavg, runs df -kP and top (two samples a second apart), and prints the result. Process command lines are shown with argument values masked.",
    "On the This device tab the same reads run on this computer, as fixed programs with no shell (Linux only: on macOS and Windows the cards do not show there).",
    "Runs only while a Host Stats card is showing and its tab is the active one.",
  ],
  options: [
    {
      key: "every",
      label: "Refresh every",
      kind: "select",
      choices: [
        { value: "15", label: "15 seconds" },
        { value: "60", label: "1 minute" },
      ],
      default: "60",
    },
    { key: "warn", label: "Warn at disk use", kind: "percent", ...WARN },
  ],
  railCards: [diskCard, memoryCard, processesCard],
};
