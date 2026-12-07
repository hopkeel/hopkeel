import type { SyncStateDto } from "../../bindings";

/** The sync state as words: a label and an optional dim detail. */
export function syncText(s: SyncStateDto): { label: string; detail?: string; tone: "ok" | "warn" | "off" } {
  switch (s.type) {
    case "UpToDate":
      return { label: "Up to date", tone: "ok" };
    case "Offline":
      return { label: "Offline", detail: `${s.queued} queued`, tone: "warn" };
    case "Behind":
      return { label: "Behind", detail: `${s.incoming} incoming`, tone: "warn" };
    case "PushFailed":
      return { label: "Sending failed", detail: s.reason, tone: "warn" };
    case "WaitingForReview":
      return { label: "Waiting for review", detail: `${s.unverified} unverified`, tone: "warn" };
    case "ChangesRefused":
      return { label: "Changes refused", detail: "nothing in your vault changed", tone: "warn" };
    case "Conflicts":
      return { label: "Conflicts", detail: `${s.paths.length} to resolve`, tone: "warn" };
    case "LocalChangesRefused":
      return { label: "Changes refused", detail: s.reason, tone: "warn" };
    case "HistoryRewritten":
      return { label: "History rewritten", tone: "warn" };
    case "LocalOnly":
      return { label: "Local only", detail: "no repository", tone: "off" };
    case "Paused":
      return { label: "Paused", detail: "changes stay on this computer", tone: "off" };
    case "NotSynced":
      return { label: "Not synced yet", tone: "off" };
    default: {
      const never: never = s;
      return never;
    }
  }
}
