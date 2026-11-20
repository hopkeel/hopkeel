/** What every Docker component acts with: the session to run on, the Docker command, and where it is shown. */
export type DockerCtx = {
  readonly key: string;
  readonly prefix: string;
  readonly hostId: string | null;
  /** The local tab: rows run on this computer, and Open shell opens another local tab. */
  readonly local: boolean;
  readonly tabId: string;
  /** Runs an action row and polls again; null on success, else the message. For dialogs, which show it themselves. */
  readonly run: (command: string, args: string[]) => Promise<string | null>;
  /** `run` for a direct button: the message shows in the view's note. */
  readonly act: (command: string, args: string[]) => void;
  /** Shows a message in the view's note ("Copy failed"). */
  readonly say: (msg: string) => void;
};

const line = {
  fill: "none",
  stroke: "currentColor",
  strokeWidth: 1.4,
  strokeLinecap: "round",
  strokeLinejoin: "round",
} as const;
/** The boards' icons. */
export const ICON = {
  down: (
    <svg width="10" height="10" viewBox="0 0 10 10" aria-hidden="true">
      <path d="M2 3.5l3 3 3-3" {...line} />
    </svg>
  ),
  chevron: (
    <svg className="dk-chev" width="12" height="12" viewBox="0 0 12 12" aria-hidden="true">
      <path d="M4 2.5 7.5 6 4 9.5" {...line} strokeWidth={1.6} />
    </svg>
  ),
};
