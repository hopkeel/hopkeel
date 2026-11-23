import type { HostSummary } from "../bindings";
import type { ExtensionManifest } from "./types";

/** A test-only extension (tests and the visual harness); never registered by the app. */
export const TEST_EXT: ExtensionManifest = {
  id: "tx",
  name: "Test Ext",
  version: "1.0.0",
  publisher: "Hopkeel",
  blurb: "Cards and a view for tests",
  permissions: ["Runs true on the host over your SSH session"],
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
    { key: "stopped", label: "Show stopped", kind: "boolean", default: true },
    { key: "warn", label: "Warn at disk use", kind: "percent", default: 80, min: 50, max: 99 },
  ],
  railCards: [{ id: "disk", title: "Disk usage", order: 45, render: () => "82%" }],
  sideViews: [{ id: "pods", title: "Pods", order: 30, render: () => "pods body" }],
};

export const host = (p: Partial<HostSummary> = {}): HostSummary => ({
  id: "h1",
  label: "prod-db",
  folder: ["prod", "db"],
  hostname: "10.0.0.1",
  port: 22,
  tags: ["docker"],
  chain_labels: [],
  chain_ids: [],
  vault_id: "v",
  totp: false,
  startup_snippet: null,
  unverified_change: null,
  unverified_waiting: 0,
  holds_secrets: false,
  username: null,
  identity: null,
  auth: null,
  terminal: null,
  ...p,
});
