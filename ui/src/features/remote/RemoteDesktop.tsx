import { Icon } from "../../app/icons";
import { requestEditor } from "../../state/ui";
import { Beta } from "./Beta";
import { ServerCard } from "./ServerCard";
import { useRemote } from "./store";
import "./settings.css";

/** Settings › Remote desktop (M3b G4): the servers this device signs in to, each with its sign-in and its options. */
export function RemoteDesktop() {
  const servers = useRemote((s) => s.servers);
  const loaded = useRemote((s) => s.loaded);
  const error = useRemote((s) => s.error);
  return (
    <section aria-label="Remote desktop settings" className="set-page rds-page">
      <div className="set-head">
        <h2>
          Remote desktop <Beta />
        </h2>
        <button type="button" className="btn btn-sm btn-primary" onClick={() => requestEditor({ kind: "guac-add" })}>
          <Icon name="add" />
          Add server
        </button>
      </div>
      <p className="set-note rds-lead">
        Open Windows, VNC and SSH desktops that your organisation publishes on a Guacamole server. Their connections
        show in Hosts, below your vaults. Servers are kept on this device only.
      </p>
      {error && (
        <p role="alert" className="err">
          Couldn't load your servers: {error}
        </p>
      )}
      {loaded && !error && servers.length === 0 && (
        <p className="rds-empty">No servers yet. Add the address your organisation gave you.</p>
      )}
      {servers.map((s) => (
        <ServerCard key={s.id} server={s} />
      ))}
    </section>
  );
}
