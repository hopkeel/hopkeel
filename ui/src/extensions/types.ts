import type { RailCard } from "../features/rail/cards";
import type { SideView } from "../features/sidepane/views";

/** An option Hopline draws on the extension's settings page; extensions draw no settings UI. */
export type OptionSpec =
  | {
      key: string;
      label: string;
      kind: "select";
      choices: readonly { value: string; label: string }[];
      default: string;
    }
  | { key: string; label: string; kind: "boolean"; default: boolean }
  | { key: string; label: string; kind: "percent"; default: number; min: number; max: number };
export type OptionValue = string | boolean | number;

/** Which hosts an extension runs on. Tags and folders match either one; a folder matches its subfolders. */
export type Where = { mode: "all" } | { mode: "match"; tags: string[]; folders: string[] } | { mode: "ask" };

/** One extension's device-local state (ruling 5). */
export type ExtensionPrefs = {
  on: boolean;
  where: Where;
  /** Stored values only; defaults come from the manifest. */
  options: Record<string, OptionValue>;
  /** Registered ids of side views the user unticked (rail cards use the rail's own hidden list). */
  hidden: string[];
  /** "Ask" answers by host id: true = Allow, false = Not here. */
  answers: Record<string, boolean>;
};

/** A contribution's `id` is local ("disk"); it is registered as "<extension id>.<id>" with `provider` = the extension's name. */
export type ExtRailCard = Omit<RailCard, "provider">;
export type ExtSideView = Omit<SideView, "provider">;

export type ExtensionManifest = {
  /** [a-z][a-z0-9-]{1,31} */
  id: string;
  name: string;
  version: string;
  publisher: "Hopline";
  /** One line in the list. */
  blurb: string;
  /** Plain words: what it runs on the host and what it reads. */
  permissions: readonly string[];
  options: readonly OptionSpec[];
  railCards?: readonly ExtRailCard[];
  sideViews?: readonly ExtSideView[];
};
