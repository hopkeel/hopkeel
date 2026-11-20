import type { TunnelDto } from "../../bindings";

/** A row as `list_tunnels` returns it; tests override what they need. */
export const row = (p: Partial<TunnelDto> & Pick<TunnelDto, "id">): TunnelDto => ({
  label: "pg",
  vault_id: "v",
  kind: "local",
  bind_addr: "127.0.0.1",
  bind_port: 15432,
  target_host: "127.0.0.1",
  target_port: 5432,
  auto_start: false,
  host_id: "h1",
  folder: null,
  through_host: "db-1",
  run_id: null,
  state: "stopped",
  bound_port: null,
  error: null,
  up_since: null,
  up: 0,
  down: 0,
  ...p,
});
