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
  /** Side-view visibility the user set, by registered id (rail cards use the rail's own hidden list). */
  views: Record<string, boolean>;
  /** "Ask" answers by host id: true = Allow, false = Not here. */
  answers: Record<string, boolean>;
};

/** What is stored: only the fields the user changed. */
export type StoredPrefs = Partial<ExtensionPrefs>;

/** A contribution's `id` is local ("disk"); it is registered as "<extension id>.<id>" with `provider` = the extension's name. */
export type ExtRailCard = Omit<RailCard, "provider">;
export type ExtSideView = Omit<SideView, "provider"> & {
  /** Left out of the Add view menu until the user ticks Visible. */
  defaultHidden?: boolean;
};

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
  /** First-run state until the user changes it; default true. */
  defaultOn?: boolean;
  /** First-run "where it runs" until the user changes it; default all hosts. */
  defaultWhere?: Where;
  railCards?: readonly ExtRailCard[];
  sideViews?: readonly ExtSideView[];
};
