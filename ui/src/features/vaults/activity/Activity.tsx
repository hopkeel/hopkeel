import { useEffect, useRef, useState } from "react";
import { commands, type ActivityDto, type ActivityGroupDto, type VaultSummaryDto } from "../../../bindings";
import { copyText } from "../../../app/clipboard";
import { Icon } from "../../../app/icons";
import { ItemMenu, isMenuKey, useItemMenu, type MenuItem } from "../../../app/ItemMenu";
import { refItems, useEditScope } from "../../../app/editTargets";
import { errText } from "../../../state/hosts";
import { showInHosts } from "../../hosts/reveal";
import { runSyncNow, useSync } from "../sync";
import { canSync } from "../vaultActions";
import { KindTag } from "../changes/ChangeCard";
import { ChangeDiff } from "../changes/ChangeDiff";
import { TAG, when } from "../changes/actions";
import "../changes/changes.css";
import "./activity.css";
import { MENU_ICON } from "../../../app/menuIcons";

const changes = (n: number) => `${n} ${n === 1 ? "change" : "changes"}`;

/** The ⋯ and right-click menu, in card order (M3-R17): View diff, Edit <thing>… for what it touched that still exists
 * (owner, 2026-12-05), Show hosts in Hosts, Copy commit id. */
function menuOf(vaultId: string, g: ActivityGroupDto, view: () => void, said: (s: string) => void): MenuItem[] {
  const folder = g.folder;
  return [
    { id: "view", label: "View diff", icon: MENU_ICON.view, onClick: view },
    ...refItems(g.edits, vaultId),
    ...(folder
      ? [
          {
            id: "hosts",
            label: "Show hosts in Hosts",
            icon: MENU_ICON.reveal,
            onClick: () => showInHosts(vaultId, folder),
          },
        ]
      : []),
    {
      id: "copy",
      label: "Copy change id",
      icon: MENU_ICON.copy,
      onClick: () =>
        void copyText(g.id).then(
          () => said(`${g.short}'s change id is copied.`),
          () => said(`Couldn't copy ${g.short}'s change id.`),
        ),
    },
  ];
}

function Group({
  vaultId,
  g,
  linked,
  menu,
  onView,
  said,
}: Readonly<{
  vaultId: string;
  g: ActivityGroupDto;
  linked: boolean;
  menu: ReturnType<typeof useItemMenu>;
  onView: (from: string) => void;
  said: (s: string) => void;
}>) {
  const stamp = `${g.short} · ${when(g.time)}`;
  // Its Edit items follow vault, host and identity changes while the page is open (review M5).
  useEditScope();
  return (
    // oxlint-disable-next-line jsx-a11y/no-noninteractive-element-interactions -- the right-click is a pointer shortcut for the card's ⋯ menu, which Shift+F10 on the card's buttons opens
    <article
      className="ch-card ac-card"
      aria-label={`${TAG[g.kind]}: ${g.text}`}
      aria-current={linked ? "true" : undefined}
      data-change={g.id}
      tabIndex={-1}
      onContextMenu={menu.onContextMenu(g.id)}
      onKeyDown={(e) => isMenuKey(e) && menu.onKey(g.id, e)}
    >
      <div className="ch-h">
        <KindTag kind={g.kind} />
        <h3>{g.text}</h3>
        <span className="ch-sp" />
        <span className="ch-stamp mono">{stamp}</span>
        <ItemMenu
          m={menu}
          id={g.id}
          items={menuOf(vaultId, g, () => onView(""), said)}
          label={`More actions for ${stamp}`}
        />
      </div>
      {g.items.map((i) => (
        <div key={i.file} className="ac-row">
          <span className="mono ac-file">{i.file}</span>
          <span>{i.text}</span>
          {i.security ? (
            <span className="ch-flag">
              <Icon name="warn" />
              Security-relevant
            </span>
          ) : (
            <span />
          )}
          <button
            type="button"
            className="btn btn-sm"
            data-view={i.file}
            aria-label={`View diff for ${i.file}`}
            onClick={() => onView(i.file)}
          >
            View diff
          </button>
        </div>
      ))}
    </article>
  );
}

/** Vault › Activity (M3Summaries B): each sync round newest first, with the trusted changes it applied in words.
 * `change` (a deep link or a notice's Open) is outlined and takes focus once. View diff opens the change's diff in
 * place; unverified changes never show here (they are on Changes). */
export function Activity({ vault, change }: Readonly<{ vault: VaultSummaryDto; change?: string }>) {
  const running = useSync((s) => !!s.running[vault.id]);
  const [data, setData] = useState<ActivityDto | null>(null);
  const [err, setErr] = useState<string | null>(null);
  const [status, setStatus] = useState("");
  const [open, setOpen] = useState<{ id: string; short: string; from: string } | null>(null);
  const menu = useItemMenu();
  const list = useRef<HTMLDivElement>(null);
  // Where focus goes once the list renders: the linked group (once), or back to what opened a diff.
  const want = useRef<{ id: string; from: string } | null>(change ? { id: change, from: "" } : null);
  // Reload after every round (its state may not change: UpToDate → UpToDate after applying).
  const lastAt = useSync((s) => s.lastAt[vault.id] ?? 0);
  const stamp = `${JSON.stringify(vault.state)}:${lastAt}`;
  useEffect(() => {
    let live = true;
    commands.listActivity(vault.id).then(
      (d) => live && (setData(d), setErr(null)),
      (e: unknown) => live && setErr(errText(e)),
    );
    return () => {
      live = false;
    };
    // oxlint-disable-next-line react/exhaustive-effect-dependencies -- stamp is the trigger: reload after a round
  }, [vault.id, stamp]);

  // Focus after the list renders (A-05): DOM work in an effect, through the list's ref.
  useEffect(() => {
    const w = want.current;
    const root = list.current;
    if (!w || open || !data || !root) return;
    want.current = null;
    const card = root.querySelector<HTMLElement>(`[data-change="${CSS.escape(w.id)}"]`);
    // A link to a change the log no longer holds (or one never synced here) says so (A-05).
    if (!card) return void setStatus("That change isn't in Activity.");
    const view = w.from ? card.querySelector<HTMLElement>(`[data-view="${CSS.escape(w.from)}"]`) : null;
    (view ?? card).focus();
  }, [data, open]);

  if (open)
    return (
      <ChangeDiff
        vaultId={vault.id}
        id={open.id}
        short={open.short}
        crumb="Activity"
        onBack={() => {
          want.current = open;
          setOpen(null);
        }}
      />
    );
  return (
    <div className="ch-page">
      <div className="ch-ph">
        <h2>Activity</h2>
        <span className="ch-sp" />
        <button
          type="button"
          className="btn btn-sm"
          disabled={!canSync(vault) || running}
          onClick={() => void runSyncNow(vault.id)}
        >
          {running ? "Syncing…" : "Sync now"}
        </button>
      </div>
      {/* A reload that fails (Busy during a round) is said over the last list. */}
      {err && (
        <p role="alert" className="err">
          {err}
        </p>
      )}
      <p role="status" className="v-sronly">
        {status}
      </p>
      <div className="ch-list" ref={list}>
        {!data && !err && <p className="dim">Loading…</p>}
        {data?.rounds.length === 0 && (
          <p className="dim">Nothing synced yet. Changes others make appear here after a sync.</p>
        )}
        {data?.rounds.map((r) => (
          <section key={`${r.at}:${r.groups[0]?.id ?? ""}`} className="ch-list" aria-label={`Synced ${when(r.at)}`}>
            <h3 className="ch-h3">
              Synced {when(r.at)} · {changes(r.groups.length)}
            </h3>
            {r.groups.map((g) => (
              <Group
                key={g.id}
                vaultId={vault.id}
                g={g}
                linked={g.id === change}
                menu={menu}
                onView={(from) => setOpen({ id: g.id, short: g.short, from })}
                said={setStatus}
              />
            ))}
          </section>
        ))}
      </div>
    </div>
  );
}
