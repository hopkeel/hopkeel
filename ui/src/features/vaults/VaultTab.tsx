import { useEffect, useState } from "react";
import { commands, type VaultOverviewDto } from "../../bindings";
import { errText, useHosts } from "../../state/hosts";
import { Icon } from "../../app/icons";
import { Activity } from "./activity/Activity";
import { Changes } from "./changes/Changes";
import { Members } from "./members/Members";
import { Overview } from "./Overview";
import { SECTIONS, useVaultTab, type VaultSection } from "./store";
import { VaultSettings } from "./VaultSettings";
import { syncText } from "./syncText";
import { runSyncNow, useSync } from "./sync";
import { canSync } from "./vaultActions";
import { readOnlyWhy } from "./readOnly";
import "./vaults.css";

const ROLE: Record<string, string> = { owner: "Owner", admin: "Admin", member: "Member" };

/** The Vault tab: a section nav (M3VaultHome) and the section's page. */
export function VaultTab() {
  const { id, section, change } = useVaultTab((s) => s.tab);
  const running = useSync((s) => !!s.running[id]);
  const vault = useHosts((s) => s.vaults.find((v) => v.id === id));
  const go = (next: VaultSection) => useVaultTab.setState({ tab: { id, section: next } });
  if (!vault)
    return (
      <div className="vault-tab">
        <p className="empty">This vault is not open. Pick one from the Hosts list.</p>
      </div>
    );
  const st = syncText(vault.state);
  const paused = vault.state.type === "Paused";
  return (
    <div className="vault-tab">
      <nav className="v-snav" aria-label="Vault sections">
        <div className="v-vh">
          <span className="v-vhn">{vault.name}</span>
          {vault.remote && <span className="v-vhr mono">{vault.remote}</span>}
        </div>
        {/* A team vault reviews nothing (owner 2026-11-23): no Changes. */}
        {SECTIONS.filter((s) => s.id !== "changes" || vault.role === "owner").map((s) => (
          <button
            key={s.id}
            type="button"
            className="v-navi"
            aria-current={section === s.id ? "page" : undefined}
            onClick={() => go(s.id)}
          >
            {s.label}
            {s.id === "changes" && vault.unverified > 0 && (
              <span className="v-cnt" aria-label={`${vault.unverified} waiting for review`}>
                {vault.unverified}
              </span>
            )}
          </button>
        ))}
      </nav>
      {section === "members" ? (
        <section className="v-page" aria-label={`${vault.name} members and access`}>
          <Members vault={vault} />
        </section>
      ) : section === "activity" ? (
        <section className="v-page" aria-label={`${vault.name} activity`}>
          {/* A new link remounts it, so the linked group is outlined and focused once per link. */}
          <Activity key={`${vault.id}:${change ?? ""}`} vault={vault} change={change} />
        </section>
      ) : section === "changes" && vault.role === "owner" ? (
        <section className="v-page" aria-label={`${vault.name} changes`}>
          <Changes key={vault.id} vault={vault} />
        </section>
      ) : (
        <section className="v-page" aria-label={`${vault.name} ${section === "settings" ? "settings" : "overview"}`}>
          <div className="v-ph">
            <h2>{vault.name}</h2>
            <span className="v-tag" data-role={vault.role}>
              {ROLE[vault.role] ?? vault.role}
            </span>
            {vault.read_only && (
              <span className="v-chip" title={readOnlyWhy(vault) ?? undefined}>
                <Icon name="lock" />
                Read-only
              </span>
            )}
            <span className="v-state" data-tone={st.tone}>
              <span className="v-sd" aria-hidden="true" />
              {st.label}
              {st.detail && <span className="dim"> · {st.detail}</span>}
            </span>
            <button
              type="button"
              className="btn btn-sm"
              disabled={!canSync(vault) || running}
              title={
                paused ? "Sync is paused for this vault" : !vault.remote ? "This vault has no repository" : undefined
              }
              onClick={() => void runSyncNow(id)}
            >
              {running ? "Syncing…" : "Sync now"}
            </button>
          </div>
          {section === "settings" ? <VaultSettings vault={vault} /> : <OverviewLoader id={id} />}
        </section>
      )}
    </div>
  );
}

function OverviewLoader({ id }: Readonly<{ id: string }>) {
  const [loaded, setLoaded] = useState<{ o: VaultOverviewDto; at: string } | null>(null);
  const [err, setErr] = useState<string | null>(null);
  const summary = useHosts((s) => s.vaults.find((v) => v.id === id));
  // Reload when the vault's state changes (a sync, a review), not on every render.
  const stamp = summary ? JSON.stringify(summary.state) + summary.unverified + summary.conflicts : "";
  useEffect(() => {
    let live = true;
    commands.vaultOverview(id).then(
      (v) => live && (setLoaded({ o: v, at: stamp }), setErr(null)),
      (e: unknown) => live && setErr(errText(e)),
    );
    return () => {
      live = false;
    };
  }, [id, stamp]);
  if (err)
    return (
      <p role="alert" className="err v-pad">
        {err}
      </p>
    );
  return loaded ? <Overview o={loaded.o} /> : <p className="dim v-pad">Loading…</p>;
}
