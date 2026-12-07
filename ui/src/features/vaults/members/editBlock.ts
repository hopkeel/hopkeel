import type { EditBlock } from "../../../bindings";

const list = (names: readonly string[], or: string) =>
  names.length <= 1 ? (names[0] ?? "") : `${names.slice(0, -1).join(", ")} ${or} ${names[names.length - 1] ?? ""}`;

/** Why this computer can't change members (F3, board UsabilityMembers): said beside the greyed actions. */
export function blockText(b: EditBlock): string {
  switch (b.type) {
    case "NotAdmin":
      return b.admins.length > 0
        ? `Only admins invite and change members. Admins here: ${list(b.admins, "and")}.`
        : "Only admins invite and change members.";
    case "DeviceNotAdded": {
      const where = b.devices.length > 0 ? list(b.devices, "or") : "your other device";
      return `This computer isn't ${b.admin ? "an admin device" : "added to this vault"} yet. Add it from Settings › Devices on ${where}.`;
    }
    case "ReadOnly": {
      const r = b.reason;
      switch (r.type) {
        case "Recovered":
        case "FolderAccess":
          return `Read-only: ${r.message}`;
        case "NewerFormat":
          return "Read-only: a newer version of Hopkeel wrote this vault. Update Hopkeel to change it here.";
        case "NotAMember":
          return "Read-only: this computer isn't a member of this vault.";
      }
    }
  }
}
