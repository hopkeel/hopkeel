import { useId } from "react";
import { type ProxyForm, type ProxyType } from "../../bindings";
import { BlockedHint, InheritRow, levelName, type Inherited, type Level } from "./common";

/** The proxy fields of a host or folder form. */
export type ProxyFields = { proxy: ProxyForm | null; no_proxy: boolean };

const KINDS: Record<ProxyType, { name: string; port: number }> = {
  socks5: { name: "SOCKS5", port: 1080 },
  http: { name: "HTTP CONNECT", port: 8080 },
};
const NONE = "none";

const proxyText = (p: ProxyForm) => `${KINDS[p.kind].name} ${p.host}:${p.port}`;

/** Like core proxy resolution: the nearest folder setting `proxy` or `no_proxy` decides; null means direct. */
export function inheritedProxy(chain: Level[]): Inherited<ProxyForm | null> {
  for (const l of [...chain].reverse()) {
    if (l.s.proxy) return { value: l.s.proxy, from: levelName(l.path) };
    if (l.s.no_proxy) return { value: null, from: levelName(l.path) };
  }
  return null;
}

/** First-hop proxy: Inherit / Direct / SOCKS5 / HTTP CONNECT, with its fields once one is chosen. The stored password is never shown. */
export function ProxyRow({
  value,
  inherited,
  onChange,
  secretWhy = null,
}: Readonly<{
  value: ProxyFields;
  inherited: Inherited<ProxyForm | null>;
  onChange: (v: ProxyFields) => void;
  /** Why the password can't be set or removed here (the admin-only rule), null when it can. */
  secretWhy?: string | null;
}>) {
  const whyId = useId();
  const { proxy, no_proxy } = value;
  // A stored password the rule keeps: no switch that would drop it (Inherit, None, no username).
  const keeps = !!secretWhy && !!proxy?.has_password;
  const choice = no_proxy ? NONE : (proxy?.kind ?? "");
  const inh = inherited && { value: inherited.value ? proxyText(inherited.value) : "Direct", from: inherited.from };
  const patch = (p: Partial<ProxyForm>) => proxy && onChange({ proxy: { ...proxy, ...p }, no_proxy: false });
  const pick = (v: string) => {
    if (v === "") onChange({ proxy: null, no_proxy: false });
    else if (v === NONE) onChange({ proxy: null, no_proxy: true });
    else if (v === "socks5" || v === "http")
      onChange({
        proxy: {
          kind: v,
          host: proxy?.host ?? "",
          port: proxy?.port ?? KINDS[v].port,
          username: proxy?.username ?? null,
          password: proxy?.password ?? null,
          has_password: proxy?.has_password ?? false,
        },
        no_proxy: false,
      });
  };
  return (
    <InheritRow
      label="Proxy"
      own={choice !== ""}
      inherited={inh}
      reset={keeps ? undefined : () => onChange({ proxy: null, no_proxy: false })}
    >
      <select
        aria-label="Proxy type"
        value={choice}
        aria-describedby={keeps ? whyId : undefined}
        onChange={(e) => pick(e.target.value)}
      >
        <option value="" disabled={keeps}>
          Inherit: {inh ? `${inh.value} (from ${inh.from})` : "direct"}
        </option>
        <option value={NONE} disabled={keeps}>
          None — connect directly
        </option>
        <option value="socks5">{KINDS.socks5.name}</option>
        <option value="http">{KINDS.http.name}</option>
      </select>
      {proxy && (
        <div className="term-ed">
          <label>
            Proxy host
            <input required value={proxy.host} onChange={(e) => patch({ host: e.target.value })} />
          </label>
          <label>
            Proxy port
            <input
              type="number"
              min={1}
              max={65535}
              required
              value={proxy.port}
              onChange={(e) => patch({ port: Number(e.target.value) })}
            />
          </label>
          <label>
            Proxy username
            <input
              autoComplete="off"
              value={proxy.username ?? ""}
              disabled={keeps}
              aria-describedby={keeps ? whyId : undefined}
              onChange={(e) => patch({ username: e.target.value || null })}
            />
          </label>
          <label>
            Proxy password
            <input
              type="password"
              autoComplete="new-password"
              value={proxy.password ?? ""}
              disabled={!proxy.username || !!secretWhy}
              aria-describedby={secretWhy ? whyId : undefined}
              placeholder={proxy.has_password ? "Stored — leave blank to keep" : ""}
              onChange={(e) => patch({ password: e.target.value || null })}
            />
          </label>
          {proxy.has_password && (
            <button
              type="button"
              className="link-btn"
              disabled={!!secretWhy}
              aria-describedby={secretWhy ? whyId : undefined}
              onClick={() => patch({ has_password: false, password: null })}
            >
              Remove stored password
            </button>
          )}
          <BlockedHint id={whyId} reason={secretWhy} />
        </div>
      )}
    </InheritRow>
  );
}
