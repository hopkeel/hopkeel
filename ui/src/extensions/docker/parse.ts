/** Pure, fail-safe parsers for the Docker rows' output (untrusted remote text): junk lines are skipped, never thrown. */

/** The same rule `ext_exec` applies to a ContainerId argument (compose project names fit it too). */
export const CID = /^[A-Za-z0-9][A-Za-z0-9_.-]{0,127}$/;
/** The Docker command option's values (ruling 6); the `ext_exec` rows accept only these. */
export const DOCKER_CMDS = ["docker", "sudo -n docker", "podman"] as const;
/** `ext_exec`'s AbsPath rule: absolute, at most 4096 bytes, no control character. */
const absPath = (p: string) => p.startsWith("/") && new TextEncoder().encode(p).length <= 4096 && !/\p{Cc}/u.test(p);

export type Health = "healthy" | "unhealthy" | "starting" | null;
export type Container = {
  readonly id: string;
  readonly name: string;
  readonly image: string;
  /** running, exited, paused… */
  readonly state: string;
  readonly running: boolean;
  /** As shown: "Up 3 days · healthy". */
  readonly status: string;
  readonly health: Health;
  readonly ports: string;
  readonly networks: string;
  readonly project: string | null;
  readonly service: string | null;
  /** The compose config files that pass the AbsPath rule; any other file is dropped (never used in a command). */
  readonly files: readonly string[];
  /** Every compose config file label entry, valid or not. */
  readonly fileCount: number;
};

type Obj = Record<string, unknown>;
const isObj = (v: unknown): v is Obj => typeof v === "object" && v !== null && !Array.isArray(v);
const str = (v: unknown) => (typeof v === "string" ? v : typeof v === "number" ? String(v) : "");
/** Each line that is a JSON value, parsed; anything else is skipped. */
const jsonLines = (out: string): unknown[] =>
  out.split("\n").flatMap((l) => {
    try {
      // `as unknown`: JSON.parse returns any; callers narrow.
      return l.trim() ? [JSON.parse(l) as unknown] : [];
    } catch {
      return [];
    }
  });

/** `k=v,k=v` as `ps` prints labels. A segment that does not start with a `key=` belongs to the value before it
 * (values hold commas). shortcut: a value segment shaped like `key=` would start a new label; no fix short of inspect. */
export function parseLabels(s: string): Record<string, string> {
  const out: Record<string, string> = {};
  let last: string | null = null;
  for (const part of s ? s.split(",") : []) {
    const m = /^([A-Za-z0-9][A-Za-z0-9._-]*)=(.*)$/s.exec(part);
    if (m?.[1] !== undefined) out[(last = m[1])] = m[2] ?? "";
    else if (last !== null) out[last] += `,${part}`;
  }
  return out;
}

const P = "com.docker.compose.project";
const healthOf = (status: string, field: string): Health => {
  const h = field || (/\((?:health: )?(healthy|unhealthy|starting)\)/.exec(status)?.[1] ?? "");
  return h === "healthy" || h === "unhealthy" || h === "starting" ? h : null;
};

/** `ps --all --format '{{json .}}'`: one container per line. Podman's shape (Names array, Labels object) works too. */
export function parsePs(out: string): Container[] {
  return jsonLines(out).flatMap((v) => {
    if (!isObj(v)) return [];
    const id = str(v.ID ?? v.Id);
    if (!CID.test(id)) return [];
    const labels = isObj(v.Labels)
      ? Object.fromEntries(Object.entries(v.Labels).map(([k, x]) => [k, str(x)]))
      : parseLabels(str(v.Labels));
    const raw = str(v.Status);
    const health = healthOf(raw, str(v.HealthStatus));
    const files = (labels[`${P}.config_files`] ?? "").split(",").filter(Boolean);
    return [
      {
        id,
        name: (Array.isArray(v.Names) ? str(v.Names[0]) : str(v.Names).split(",")[0]) || id,
        image: str(v.Image),
        state: str(v.State),
        running: str(v.State) === "running",
        status: raw.replace(/\s*\((?:health: )?(healthy|unhealthy|starting)\)/, " · $1"),
        health,
        ports: str(v.Ports),
        networks: str(v.Networks),
        project: labels[P] || null,
        service: labels["com.docker.compose.service"] || null,
        files: files.filter(absPath),
        fileCount: files.length,
      },
    ];
  });
}

/** "18.40%" → "18.4%", as the boards. */
const pct = (s: string) => (Number.isFinite(parseFloat(s)) ? `${parseFloat(s).toFixed(1)}%` : s);
export type Usage = { cpu: string; mem: string; net: string };
/** `stats --no-stream`: usage by short id. */
export function parseStats(out: string): Map<string, Usage> {
  const m = new Map<string, Usage>();
  for (const v of jsonLines(out))
    if (isObj(v) && str(v.ID))
      m.set(str(v.ID), { cpu: pct(str(v.CPUPerc)), mem: str(v.MemUsage).split(" / ")[0] ?? "", net: str(v.NetIO) });
  return m;
}

export type Group = {
  readonly name: string;
  readonly compose: boolean;
  readonly path: string;
  /** The project name for `-p`, when it fits the ContainerId rule. */
  readonly project: string | null;
  /** The one config file project actions use; null when there are several (an override would be dropped) or none valid. */
  readonly file: string | null;
  readonly containers: readonly Container[];
  readonly running: number;
  readonly unhealthy: boolean;
};

const group = (name: string, cs: Container[], compose: boolean): Group => {
  const c = cs[0];
  const file = c && c.fileCount === 1 ? (c.files[0] ?? null) : null;
  return {
    name,
    compose,
    path: compose ? (c?.files.join(", ") ?? "") : "not part of a compose project",
    project: compose && CID.test(name) ? name : null,
    file,
    containers: cs,
    running: cs.filter((x) => x.running).length,
    unhealthy: cs.some((x) => x.health === "unhealthy"),
  };
};

/** Compose projects by name, then "Standalone" for containers without the project label. */
export function groupContainers(cs: readonly Container[]): Group[] {
  const by = new Map<string, Container[]>();
  const alone: Container[] = [];
  for (const c of cs) {
    if (c.project) by.set(c.project, [...(by.get(c.project) ?? []), c]);
    else alone.push(c);
  }
  const gs = [...by].sort(([a], [b]) => a.localeCompare(b)).map(([n, list]) => group(n, list, true));
  return alone.length ? [...gs, group("Standalone", alone, false)] : gs;
}

const UNIT: Record<string, number> = { B: 1, kB: 1e3, KB: 1e3, MB: 1e6, GB: 1e9, TB: 1e12 };
for (const [u, n] of [
  ["Ki", 1],
  ["Mi", 2],
  ["Gi", 3],
  ["Ti", 4],
] as const)
  UNIT[`${u}B`] = 1024 ** n;
/** "1.9GB (22%)" → bytes; anything unreadable is 0. */
export function sizeOf(s: string): number {
  const m = /^([\d.]+)\s*([kKMGT]?i?B)/.exec(s.trim());
  return m ? Number(m[1]) * (UNIT[m[2] ?? ""] ?? 0) || 0 : 0;
}
/** As the boards: GB with one decimal ("21 GB", "0.3 GB"), MB below 0.1 GB. */
export const fmtSize = (b: number) => (b < 1e8 ? `${Math.round(b / 1e6)} MB` : `${Number((b / 1e9).toFixed(1))} GB`);

export type DiskKind = { total: number; active: number; size: number; reclaim: number };
export type Df = { engine: string | null; images: DiskKind; containers: DiskKind; volumes: DiskKind; cache: DiskKind };
const TYPES = new Map<string, "images" | "containers" | "volumes" | "cache">([
  ["Images", "images"],
  ["Containers", "containers"],
  ["Local Volumes", "volumes"],
  ["Build Cache", "cache"],
]);

/** The `system_df` row: the engine version as a JSON string line, then one line per kind. Null without the kinds. */
export function parseDf(out: string): Df | null {
  const zero = { total: 0, active: 0, size: 0, reclaim: 0 };
  const d: Df = { engine: null, images: zero, containers: zero, volumes: zero, cache: zero };
  let seen = false;
  for (const v of jsonLines(out)) {
    if (typeof v === "string") d.engine = v.slice(0, 40);
    if (!isObj(v)) continue;
    const k = TYPES.get(str(v.Type));
    if (!k) continue;
    seen = true;
    d[k] = {
      total: Number(str(v.TotalCount)) || 0,
      active: Number(str(v.Active)) || 0,
      size: sizeOf(str(v.Size)),
      reclaim: sizeOf(str(v.Reclaimable)),
    };
  }
  return seen ? d : null;
}

export type PruneKind = "image" | "container" | "builder" | "volume" | "system";
export type Item = { name: string; size: string };
const list = (v: Obj, k: string) => (Array.isArray(v[k]) ? v[k].filter(isObj) : []);

const STOPPED = ["exited", "created", "dead"];
/** An image reference as `ps` may print it, with the implied `:latest` ("redis", "host:5000/app"). */
const withTag = (r: string) => (/:[^/]*$/.test(r) ? r : `${r}:latest`);
const hex = (r: string) => r.replace(/^sha256:/, "");

/**
 * From `system df -v`: what each prune row removes (see the rows in ext.rs), in the order shown. `system` (ruling
 * P40) is what the container, image and builder prunes remove when run in that order: an image whose containers are
 * all stopped goes too, since the first step removes them.
 */
export function previewItems(out: string, kind: PruneKind): Item[] {
  const v = jsonLines(out).find(isObj);
  if (!v) return [];
  const cs = list(v, "Containers");
  const rows = list(v, "Images");
  /** A container's image reference as an image id: a tag resolved through the image rows (a multi-tag image has one
   * row per tag, all with its id), or an id (prefix of 12+ hex digits) as is. */
  const idOf = (r: string) => {
    const row = rows.find((i) => `${str(i.Repository)}:${str(i.Tag)}` === withTag(r));
    if (row) return hex(str(row.ID));
    return /^[0-9a-f]{12,64}$/.test(hex(r)) ? hex(r) : null;
  };
  /** The containers using image `i`, matched by image id whatever tag they name it by. */
  const users = (i: Obj) =>
    cs.filter((c) => {
      const id = idOf(str(c.Image));
      return id !== null && hex(str(i.ID)).startsWith(id);
    });
  const unused = (i: Obj, cascade: boolean) => {
    if (str(i.Containers) === "0") return true;
    const u = users(i);
    return cascade && u.length === Number(str(i.Containers)) && u.every((c) => STOPPED.includes(str(c.State)));
  };
  const images = (cascade = false) =>
    rows
      .filter((i) => unused(i, cascade))
      .map((i) => ({
        name: str(i.Repository) && str(i.Repository) !== "<none>" ? `${str(i.Repository)}:${str(i.Tag)}` : str(i.ID),
        size: str(i.Size),
      }));
  const containers = () =>
    cs.filter((c) => STOPPED.includes(str(c.State))).map((c) => ({ name: str(c.Names), size: str(c.Size) }));
  const cache = () =>
    list(v, "BuildCache")
      .filter((b) => String(b.InUse) === "false")
      .map((b) => ({ name: str(b.Description) || str(b.ID), size: str(b.Size) }));
  switch (kind) {
    case "image":
      return images();
    case "container":
      return containers();
    case "builder":
      return cache();
    case "volume":
      return list(v, "Volumes")
        .filter((x) => str(x.Links) === "0")
        .map((x) => ({ name: str(x.Name), size: str(x.Size) }));
    case "system":
      return [...containers(), ...images(true), ...cache()];
  }
}

export type Details = {
  readonly env: readonly (readonly [string, string])[];
  /** The allow-listed inspect fields as pretty JSON (ruling P41), env names only with values masked. */
  readonly text: string;
  readonly restarts: number | null;
  readonly restart: string;
  readonly created: string;
  readonly command: string;
  readonly networks: string;
  readonly mounts: string;
};
export const MASK = "••••••••";
const pick = (o: Obj, keys: readonly string[]): Obj =>
  Object.fromEntries(keys.filter((k) => k in o).map((k) => [k, o[k]]));

/** `inspect <id>`: the first object of its array, or null. */
export function parseInspect(out: string): Details | null {
  let all: unknown;
  try {
    all = JSON.parse(out);
  } catch {
    return null;
  }
  const v = Array.isArray(all) ? all[0] : null;
  if (!isObj(v)) return null;
  const cfg = isObj(v.Config) ? v.Config : {};
  const rawEnv = Array.isArray(cfg.Env) ? cfg.Env.map(str) : [];
  const env = rawEnv.map((e) => {
    const i = e.indexOf("=");
    return i < 0 ? ([e, ""] as const) : ([e.slice(0, i), e.slice(i + 1)] as const);
  });
  const ns = isObj(v.NetworkSettings) ? v.NetworkSettings : {};
  const nets = isObj(ns.Networks) ? ns.Networks : {};
  const host = isObj(v.HostConfig) && isObj(v.HostConfig.RestartPolicy) ? v.HostConfig.RestartPolicy : {};
  const mounts = Array.isArray(v.Mounts) ? v.Mounts.filter(isObj) : [];
  // Ruling P41: only these fields reach the page. Anything else (Args, CreateCommand, Env values…) may hold secrets.
  const state = isObj(v.State) ? v.State : {};
  const shown = {
    ...pick(v, ["Id", "Name", "Created", "Image"]),
    // Not State.Health.Log: healthcheck output may print secrets.
    State: {
      ...pick(state, ["Status", "Running", "Paused", "Restarting", "ExitCode", "StartedAt", "FinishedAt"]),
      ...(isObj(state.Health) ? { Health: pick(state.Health, ["Status", "FailingStreak"]) } : {}),
    },
    Config: {
      ...pick(cfg, ["Image", "Cmd", "Entrypoint", "WorkingDir", "Labels"]),
      Env: env.map(([k]) => `${k}=${MASK}`),
    },
    HostConfig: { RestartPolicy: host },
    Mounts: mounts.map((m) => pick(m, ["Source", "Destination", "Mode"])),
    NetworkSettings: {
      Ports: ns.Ports ?? null,
      Networks: Object.fromEntries(Object.entries(nets).map(([n, x]) => [n, isObj(x) ? pick(x, ["IPAddress"]) : {}])),
    },
  };
  const words = (x: unknown) => (Array.isArray(x) ? x.map(str) : typeof x === "string" ? [x] : []);
  return {
    env,
    text: JSON.stringify(shown, null, 2),
    restarts: typeof v.RestartCount === "number" ? v.RestartCount : null,
    restart: str(host.Name),
    created: str(v.Created).replace(/\.\d+Z$/, "Z"),
    command: [...words(cfg.Entrypoint), ...words(cfg.Cmd)].join(" "),
    networks: Object.entries(nets)
      .map(([n, x]) => (isObj(x) && str(x.IPAddress) ? `${n} (${str(x.IPAddress)})` : n))
      .join(", "),
    mounts: mounts
      .map((m) => `${str(m.Name) || str(m.Source)} → ${str(m.Destination)}${m.RW === false ? " (ro)" : ""}`)
      .join(", "),
  };
}

/** Open shell's startup input (ruling P2): built only from a listed prefix and a valid id, quoted as `ext_exec` does. */
export function shellInput(prefix: string, id: string): string | null {
  // Widened only to call includes with a plain string.
  if (!(DOCKER_CMDS as readonly string[]).includes(prefix) || !CID.test(id)) return null;
  return `${prefix} exec -it '${id.replace(/'/g, "'\\''")}' sh\n`;
}
