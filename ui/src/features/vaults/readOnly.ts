import type { VaultSummaryDto } from "../../bindings";

type ReadOnlyFacts = Pick<VaultSummaryDto, "read_only" | "read_only_reason">;

/** Why vault `v` is read-only on this device, in one short sentence; null when it isn't (or isn't open). */
export function readOnlyWhy(v: ReadOnlyFacts | undefined): string | null {
  if (!v?.read_only) return null;
  const r = v.read_only_reason;
  switch (r?.type) {
    case "FolderAccess":
      return "Made with a test build of Hopkeel that had folder access.";
    case "Recovered":
      return "This device was recovered. Ask an admin to re-add it.";
    case "NewerFormat":
      return "Made by a newer version of Hopkeel. Update to edit it.";
    case "NotAMember":
      return "This device isn't a member of this vault.";
    case undefined:
      return "This vault is read-only on this device.";
  }
}
