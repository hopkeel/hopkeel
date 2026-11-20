import type { ExtensionManifest } from "../types";
import { containersCard } from "./card";
import { dockerView } from "./DockerView";
import { ID } from "./useDocker";

export const DOCKER: ExtensionManifest = {
  id: ID,
  name: "Docker",
  version: "1.0.0",
  publisher: "Hopline",
  blurb: "Compose projects, containers, images, logs, clean up",
  permissions: [
    "Runs docker commands on the host over your SSH session: lists containers, their usage and disk use, and images, and runs the actions you choose (start, stop, restart, remove, compose up/restart/pull/down, remove an image, prune).",
    "Reads container logs (the last 500 lines) and environment (values hidden until you reveal one).",
    "On the This device tab the same docker commands run on this computer, as fixed programs with no shell and never with sudo (not yet on Windows).",
    "Runs only while the Docker view or its card is showing and its tab is the active one.",
  ],
  options: [
    {
      key: "every",
      label: "Refresh every",
      kind: "select",
      choices: [
        { value: "10", label: "10 seconds" },
        { value: "30", label: "30 seconds" },
        { value: "60", label: "1 minute" },
      ],
      default: "30",
    },
    {
      key: "cmd",
      label: "Docker command",
      kind: "select",
      choices: [
        { value: "docker", label: "docker" },
        { value: "sudo -n docker", label: "sudo -n docker" },
        { value: "podman", label: "podman" },
      ],
      default: "docker",
    },
    { key: "stopped", label: "Stopped containers", kind: "boolean", default: true },
    { key: "preview", label: "Always preview before pruning", kind: "boolean", default: true },
  ],
  // The Extensions board: hosts tagged #docker (its "prod/" folder is the board's sample data).
  defaultWhere: { mode: "match", tags: ["docker"], folders: [] },
  sideViews: [dockerView],
  railCards: [containersCard],
};
