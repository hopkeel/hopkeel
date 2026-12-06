import { useEffect, useRef, useState, type ReactNode } from "react";
import { Icon, IconButton } from "../../app/icons";
import { osGlyph } from "../os/osShape";
import { OsGlyph } from "../os/OsGlyph";
import { useHostOs } from "../os/osCache";
import { openDeepLink } from "./deepLink";
import { ago, groupNotices, markAllRead, markRead, notify, useNotices, type Notice } from "./store";
import "./notify.css";

export const EMPTY_COPY = "Transfers, connections, runs, key jobs, vault changes and extension questions show up here.";

const LEAD: Record<NonNullable<Notice["glyph"]>, ReactNode> = {
  run: <path d="M3 2v8l7-4z" strokeLinejoin="round" />,
  key: (
    <>
      <circle cx="4.5" cy="9.5" r="2.8" />
      <path d="M6.5 7.5 12 2M10 4l1.6 1.6" />
    </>
  ),
  lock: (
    <>
      <rect x="2.5" y="6" width="9" height="6.5" rx="1.2" />
      <path d="M4.5 6V4.3a2.5 2.5 0 0 1 5 0V6" />
    </>
  ),
  app: (
    <>
      <path d="M3 15 L10 9 L17 5" strokeWidth="1.6" strokeLinecap="round" stroke="var(--accent)" />
      <circle cx="3" cy="15" r="2.3" fill="var(--accent)" stroke="none" />
      <circle cx="10" cy="9" r="2.3" fill="var(--surface)" stroke="var(--accent)" strokeWidth="1.6" />
      <circle cx="17" cy="5" r="2.3" fill="var(--accent)" stroke="none" />
    </>
  ),
};

function Lead({ n }: { n: Notice }) {
  const os = useHostOs(n.hostId);
  if (n.hostId) {
    const g = osGlyph(os ?? null);
    return (
      <span className="src" aria-hidden="true">
        {g.shape === "unknown" ? (
          <span className="dot" data-state="up" style={{ margin: "3px" }} />
        ) : (
          <OsGlyph glyph={g} />
        )}
      </span>
    );
  }
  const g = n.glyph ?? "app";
  const size = g === "app" ? 20 : g === "run" ? 12 : 14;
  return (
    <span className="src" aria-hidden="true">
      <svg
        width="13"
        height="13"
        viewBox={`0 0 ${size} ${size}`}
        fill="none"
        stroke="currentColor"
        strokeWidth="1.3"
        strokeLinecap="round"
      >
        {LEAD[g]}
      </svg>
    </span>
  );
}

/** The row is about to leave: focus goes to the next row's first control, else the previous, else the panel. */
function keepFocus(from: HTMLElement) {
  const panel = from.closest<HTMLElement>(".np");
  const rows = [...(panel?.querySelectorAll("li.ni") ?? [])];
  const i = rows.indexOf(from.closest("li.ni") as Element);
  const to = rows[i + 1] ?? rows[i - 1];
  (to?.querySelector<HTMLElement>("button") ?? panel)?.focus();
}

function Row({ n, now, close }: { n: Notice; now: number; close: () => void }) {
  const ask = n.kind === "action";
  const classes = [
    "ni",
    ask && "ask",
    !ask && !n.read && "unread",
    n.actions.length > 0 && "btns",
    n.actions.some((a) => a.icon) && "ia",
  ];
  return (
    <li className={classes.filter(Boolean).join(" ")}>
      <button
        className="nb"
        aria-label={[
          !ask && !n.read && "Unread:",
          `${n.title},`,
          [n.source, n.warn, ...(n.meta ?? []), ago(n.at, now)].filter(Boolean).join(", "),
        ]
          .filter(Boolean)
          .join(" ")}
        title={n.place ? `Opens ${n.place}` : undefined}
        onClick={() => {
          markRead(n.id);
          close();
          openDeepLink(n.link);
        }}
      >
        {(ask || !n.read) && <span className={`nd ${ask ? "ask" : "new"}`} aria-hidden="true" />}
        <span className="nt">
          <span className="tx">{n.title}</span>
        </span>
        <span className="nm">
          <Lead n={n} />
          {[n.source, n.warn, ...(n.meta ?? []), ago(n.at, now)].map(
            (p, i) =>
              p && (
                <span key={i} className={i === 1 ? "nmp nmw" : "nmp"}>
                  {i > 0 && <span className="sep2">·</span>}
                  {p}
                </span>
              ),
          )}
        </span>
        <span className="nopen" aria-hidden="true">
          <span className="ol">Open</span>
          <svg width="10" height="10" viewBox="0 0 10 10">
            <path
              d="M3.5 2 7 5 3.5 8"
              fill="none"
              stroke="currentColor"
              strokeWidth="1.4"
              strokeLinecap="round"
              strokeLinejoin="round"
            />
          </svg>
        </span>
      </button>
      {ask ? (
        <IconButton
          icon="clock"
          label={`Snooze ${n.title} for 1 hour`}
          className="nx"
          onClick={(e) => (keepFocus(e.currentTarget), notify.snooze(n.id))}
        />
      ) : (
        <IconButton
          icon="close"
          label={`Dismiss ${n.title}`}
          className="nx"
          onClick={(e) => (keepFocus(e.currentTarget), notify.dismiss(n.id))}
        />
      )}
      {n.actions.length > 0 && (
        <span className="na">
          {n.actions.map((a) =>
            a.icon ? (
              <IconButton
                key={a.label}
                icon={a.icon === "retry" ? "refresh" : "play"}
                label={a.label}
                onClick={() => {
                  a.run();
                }}
              />
            ) : (
              <button
                key={a.label}
                className={a.primary ? "tb pri" : "tb"}
                aria-label={a.name}
                onClick={() => {
                  if (a.leaves) markRead(n.id);
                  if (a.dialog || a.leaves) close();
                  a.run();
                }}
              >
                {a.label}
              </button>
            ),
          )}
        </span>
      )}
    </li>
  );
}

function Group({
  id,
  title,
  count,
  items,
  now,
  close,
}: {
  id: string;
  title: string;
  count?: number;
  items: Notice[];
  now: number;
  close: () => void;
}) {
  if (!items.length) return null;
  return (
    <section className="np-g" aria-labelledby={id}>
      <h3 id={id}>
        {title}
        {count ? (
          <span className="c" aria-hidden="true">
            {count}
          </span>
        ) : null}
      </h3>
      <ul className="np-l">
        {items.map((n) => (
          <Row key={n.id} n={n} now={now} close={close} />
        ))}
      </ul>
    </section>
  );
}

/** Non-modal dialog under the bell (n-M3A11y): the groups, each a heading and a list. Outside press and Esc close it. */
export function Panel({
  right,
  anchor,
  onClose,
}: {
  right: number;
  anchor: React.RefObject<HTMLElement | null>;
  onClose: () => void;
}) {
  const items = useNotices((s) => s.items);
  const root = useRef<HTMLElement>(null);
  // Ages and the hour boundary move on while it is open.
  const [now, setNow] = useState(() => Date.now());
  const g = groupNotices(items, now);
  const empty = !g.ask.length && !g.now.length && !g.earlier.length;
  const unread = items.some((n) => n.kind === "notice" && !n.read);
  useEffect(() => root.current?.focus(), []);
  useEffect(() => {
    const t = setInterval(() => setNow(Date.now()), 30_000);
    return () => clearInterval(t);
  }, []);
  useEffect(() => {
    const away = (e: PointerEvent) => {
      const t = e.target;
      if (t instanceof Node && !root.current?.contains(t) && !anchor.current?.contains(t)) onClose();
    };
    document.addEventListener("pointerdown", away);
    return () => document.removeEventListener("pointerdown", away);
  }, [anchor, onClose]);
  return (
    // oxlint-disable-next-line jsx-a11y/no-noninteractive-element-interactions -- Escape closes the dialog from anywhere inside it
    <section
      ref={root}
      id="notif-panel"
      className="np"
      data-empty={empty || undefined}
      style={{ right }}
      role="dialog"
      aria-modal="false"
      aria-labelledby="np-title"
      tabIndex={-1}
      onKeyDown={(e) => {
        if (e.key === "Escape") {
          e.stopPropagation();
          onClose();
        }
      }}
    >
      <div className="np-h">
        <h2 id="np-title">Notifications</h2>
        <button className="np-btn" aria-disabled={!unread} onClick={unread ? markAllRead : undefined}>
          Mark all read
        </button>
      </div>
      {empty ? (
        <div className="np-empty">
          <Icon name="bell" size={16} className="np-bell" />
          <p className="np-e1">You're all caught up</p>
          <p className="np-e2">{EMPTY_COPY}</p>
        </div>
      ) : (
        <div className="np-b">
          <Group id="g-ask" title="Needs an answer" count={g.ask.length} items={g.ask} now={now} close={onClose} />
          <Group id="g-now" title="Now" items={g.now} now={now} close={onClose} />
          <Group id="g-earlier" title="Earlier today" items={g.earlier} now={now} close={onClose} />
        </div>
      )}
    </section>
  );
}
