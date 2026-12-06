import { protocolWord } from "../features/remote/words";
import type { CSSProperties, ReactNode } from "react";
import { useLocalInfo } from "../features/local/local";
import { useHostOs } from "../features/os/osCache";
import { osGlyph, osName, type Glyph } from "../features/os/osShape";
import { useVaultLook, useVaultOf } from "../features/vaults/colours";
import { OsMark } from "../features/os/OsGlyph";
import { conflictCount, useFiles } from "../features/files/useSftp";
import type { ThemeId } from "../features/terminal/themes";
import { useTermTheme } from "../features/terminal/useTermTheme";
import { useHosts } from "../state/hosts";
import { useBroadcast } from "../features/panes/Broadcast";
import { useFocused } from "../features/panes/panes";
import { useOnScreen } from "../features/split/split";
import { isTabPinned, useSessions } from "../state/sessions";
import { percentWords, useTaskFace, type ProgressState } from "../features/session/finished";
import { Icon } from "./icons";
import { useUnseen } from "./sessionMarks";
import { STATUS_LABEL, envTag, sessionStatus, useProgramTitle, type Status } from "./tabInfo";

/** What a tab shows, for its tab in the strip and its row in the "+N" menu. */
export type TabFaceProps = {
  label: string;
  /** What the session is running, after the label in dim text; it truncates before the label does. */
  program?: string | null;
  lead?: ReactNode;
  env?: "PROD" | "STG" | null;
  /** Broadcast input is on in this tab: a "Broadcast" tag in the attention amber. */
  broadcast?: boolean;
  /** A background tab waits on the user (P23: a transfer conflict): an amber dot and a description. */
  attention?: boolean;
  /** A pane of the tab is saving its output (P96): "Saving" after the name. */
  saving?: boolean;
  /** Task 21: the percent a command reports (OSC 9;4), else how long a long command has run ("18 min"). */
  percent?: number | null;
  elapsed?: string | null;
  /** How the percent stands (OSC 9;4 error or paused read differently). */
  progress?: ProgressState;
  /** A command (or the session) finished out of sight and the tab hasn't been seen since: a tick. */
  done?: boolean;
};

/** Lead mark, label, program, env tag and the Broadcast / attention marks: the inside of a tab. */
export function TabFace({
  label,
  program,
  lead,
  env,
  broadcast,
  attention,
  saving,
  percent,
  elapsed,
  progress,
  done,
}: Readonly<TabFaceProps>) {
  return (
    <>
      {lead}
      <span className="tab-name">{label}</span>
      {program && <span className="tab-prog">· {program}</span>}
      {env && (
        <span className="env" data-env={env}>
          {env}
        </span>
      )}
      {broadcast && <span className="env tab-bc">Broadcast</span>}
      {saving && <span className="tab-sv">Saving</span>}
      {percent != null ? (
        <span className="tab-task" data-state={progress}>
          {percent}%{progress === "error" ? " failed" : progress === "paused" ? " paused" : ""}
        </span>
      ) : (
        elapsed && <span className="tab-task">{elapsed}</span>
      )}
      {done && (
        <span className="tab-done" aria-hidden="true">
          <Icon name="check" />
        </span>
      )}
      {attention && <span className="tab-attn" aria-hidden="true" />}
    </>
  );
}

/** The tab's (or row's) background fill to the reported percent; tabbar.css draws it where `data-prog` is set. */
export const progressFill = (percent: number | null | undefined): CSSProperties =>
  percent == null ? {} : ({ "--p": `${percent}%` } as CSSProperties); // a custom property is not in CSSProperties

export type SessionView = TabFaceProps & {
  pinned: boolean;
  /** Accessible name: the content alone would run words together (status dot + title + env). */
  name: string;
  termTheme?: ThemeId;
  /** For the left bar's rows: the status, the OS glyph and its words, the session's vault and whether it dropped. */
  status: Status;
  glyph: Glyph;
  osText: string | null;
  colour: string;
  vaultShort: string;
  /** The vault's full name (the view's pane titles). */
  vaultName: string;
  dropped: boolean;
};

/**
 * A session tab's face: its focused pane's session and its host's env tag. A pinned tab shows a pin and stays compact
 * (no program). A known OS replaces the status dot with its glyph, the state riding on it as a badge; unknown keeps
 * the plain dot. `active` silences the attention mark. Null once the session is gone.
 */
const DESKTOP: Glyph = { shape: "desktop", mark: null };

export function useSessionView(id: string, active: boolean): SessionView | null {
  // A split tab shows its focused pane; attention and pinned belong to the tab.
  const sid = useFocused(id) ?? id;
  const s = useSessions((x) => x.sessions[sid]);
  const pinned = useSessions((x) => isTabPinned(x.sessions, id));
  const saving = useSessions((x) => Object.values(x.sessions).some((y) => y.tab === id && !!y.saving));
  const broadcast = useBroadcast(id).length > 0;
  const waiting = useFiles((x) => conflictCount(x.rows, id) > 0);
  const program = useProgramTitle(sid);
  const termTheme = useTermTheme(sid, null);
  const hostId = s?.hostId;
  const env = useHosts((h) => {
    const host = hostId ? h.hosts.find((x) => x.id === hostId) : undefined;
    return host ? envTag(host.tags) : null;
  });
  const cached = useHostOs(hostId);
  const localOs = useLocalInfo((x) => x.info?.os ?? null);
  const look = useVaultLook(useVaultOf(hostId));
  // A pane of the view on screen is seen, as the active tab is.
  const seen = useOnScreen(id) || active;
  const { percent, state: progress, elapsed } = useTaskFace(sid);
  const done = useUnseen((u) => u.tabs.includes(id));
  if (!s) return null;
  const task = percent != null ? `, ${percentWords(percent, progress)}` : elapsed ? `, running ${elapsed}` : "";
  const st = sessionStatus(s);
  const os = s.target.local ? localOs : (s.os ?? cached ?? null);
  // A remote desktop tab's mark is a desktop, named by its protocol (M3b G5).
  const rd = s.target.remote;
  const glyph = rd ? DESKTOP : osGlyph(os);
  const osText = rd ? protocolWord(rd.protocol) : os && glyph.shape !== "unknown" ? osName(os) : null;
  const state = STATUS_LABEL[st];
  return {
    pinned,
    termTheme,
    attention: waiting && !seen,
    label: s.title,
    // A pinned tab stays compact: its program shows on hover (the route card) and in its name only.
    program: pinned ? null : program,
    lead: (
      <>
        {pinned && <PinIcon />}
        {osText ? (
          <OsMark glyph={glyph} label={`${osText}, ${state.toLowerCase()}`} state={st} colour={look.colour} />
        ) : (
          <span className="dot" role="img" aria-label={state} data-state={st} />
        )}
      </>
    ),
    env,
    broadcast,
    saving,
    percent,
    elapsed,
    progress,
    done,
    status: st,
    glyph,
    osText,
    colour: look.colour,
    // A remote desktop belongs to its server, not a vault: the row's second line says which.
    vaultShort: rd ? `${protocolWord(rd.protocol)} · ${rd.serverName}` : look.short,
    vaultName: look.name,
    dropped: s.dropped || !!s.lost,
    name:
      osText || program
        ? [pinned && "Pinned", s.title, program, osText, state.toLowerCase(), env].filter(Boolean).join(", ") +
          (broadcast ? ", broadcast on" : "") +
          (saving ? ", saving output" : "") +
          task
        : [pinned && "Pinned", state, s.title, env, broadcast && "Broadcast"].filter(Boolean).join(" ") +
          (saving ? ", saving output" : "") +
          task,
  };
}

const PinIcon = () => (
  <svg className="tab-pin" width="12" height="12" viewBox="0 0 12 12" role="img" aria-label="Pinned">
    <path
      // A vertical push-pin: flat head bar, tapered body flaring to a collar, needle; caps stay >= 1px inside the box.
      d="M3.5 1.6h5M4.5 1.6v2.9l-2 2h7l-2-2v-2.9M6 6.5v3.9"
      fill="none"
      stroke="currentColor"
      strokeWidth="1.2"
      strokeLinejoin="round"
      strokeLinecap="round"
    />
  </svg>
);
