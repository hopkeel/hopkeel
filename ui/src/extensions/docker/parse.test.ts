import { expect, it } from "vitest";
import df from "./fixtures/df.txt?raw";
import dfv from "./fixtures/dfv.txt?raw";
import inspect from "./fixtures/inspect.txt?raw";
import ps from "./fixtures/ps.txt?raw";
import stats from "./fixtures/stats.txt?raw";
import {
  fmtSize,
  groupContainers,
  parseDf,
  parseInspect,
  parseLabels,
  parsePs,
  parseStats,
  previewItems,
  shellInput,
  sizeOf,
} from "./parse";

it("labels: a value holding commas (several config files, free text) stays whole", () => {
  expect(
    parseLabels(
      "a.b=1,com.docker.compose.project.config_files=/x/compose.yml,/x/override.yml,desc=fast, small, x=y,z=",
    ),
  ).toEqual({
    "a.b": "1",
    "com.docker.compose.project.config_files": "/x/compose.yml,/x/override.yml",
    desc: "fast, small, x=y",
    z: "",
  });
  expect(parseLabels("")).toEqual({});
});

it("ps: every container, health from the status, compose labels read", () => {
  const cs = parsePs(ps);
  expect(cs.map((c) => c.name)).toEqual([
    "app-api-1",
    "app-worker-1",
    "app-migrate-1",
    "monitoring-grafana-1",
    "watchtower",
  ]);
  const [api, , migrate, grafana, wt] = cs;
  expect(api).toMatchObject({ id: "3f9c1a2b7e04", status: "Up 3 days · healthy", health: "healthy", running: true });
  expect(api).toMatchObject({ project: "app", service: "api", files: ["/srv/app/compose.yaml"] });
  expect(migrate).toMatchObject({ running: false, status: "Exited (0) 3 days ago" });
  expect(grafana).toMatchObject({ health: "unhealthy", status: "Up 20 days · unhealthy" });
  expect(grafana?.files).toHaveLength(2);
  expect(wt).toMatchObject({ project: null, files: [] });
});

it("ps: fail-safe on junk, bad ids and the other runtime's shape", () => {
  const out = [
    "WARNING: something on stderr",
    '{"ID":"$(id)","Names":"x","State":"running"}',
    "[1,2]",
    '{"Id":"abc123","Names":["web"],"State":"running","Status":"Up 2 minutes","Labels":{"com.docker.compose.project":"p","com.docker.compose.project.config_files":"rel/compose.yml"}}',
  ].join("\n");
  const cs = parsePs(out);
  expect(cs).toHaveLength(1);
  // A relative config file is never used in a command.
  expect(cs[0]).toMatchObject({ id: "abc123", name: "web", project: "p", files: [] });
});

it("groups by compose project, Standalone last; only one valid file allows project actions", () => {
  const gs = groupContainers(parsePs(ps));
  expect(gs.map((g) => [g.name, g.running, g.containers.length, g.unhealthy])).toEqual([
    ["app", 2, 3, false],
    ["monitoring", 1, 1, true],
    ["Standalone", 1, 1, false],
  ]);
  expect(gs[0]).toMatchObject({ compose: true, path: "/srv/app/compose.yaml", file: "/srv/app/compose.yaml" });
  expect(gs[1]?.file).toBeNull();
  expect(gs[2]).toMatchObject({ compose: false, file: null, path: "not part of a compose project" });
});

it("stats: CPU, memory and net I/O by id", () => {
  const s = parseStats(stats);
  expect(s.get("a71e09c4d2f8")).toEqual({ cpu: "18.4%", mem: "1.1GiB", net: "310MB / 95MB" });
  expect(parseStats("not json\n")).toEqual(new Map());
});

it("system df: engine, counts and sizes", () => {
  const d = parseDf(df);
  expect(d?.engine).toBe("27.3.1");
  expect(d?.images).toEqual({ total: 23, active: 19, size: 8.4e9, reclaim: 1.9e9 });
  expect(d?.cache.reclaim).toBe(3.1e9);
  expect(parseDf("")).toBeNull();
});

it("sizes: decimal and binary units", () => {
  expect([sizeOf("1.9GB (22%)"), sizeOf("2.5kB"), sizeOf("1KiB"), sizeOf("0B"), sizeOf("?")]).toEqual([
    1.9e9, 2500, 1024, 0, 0,
  ]);
  expect([fmtSize(8.4e9), fmtSize(21e9), fmtSize(3e8), fmtSize(4.2e7)]).toEqual(["8.4 GB", "21 GB", "0.3 GB", "42 MB"]);
});

it("prune preview lists exactly what each prune removes", () => {
  expect(previewItems(dfv, "image")).toEqual([
    { name: "ghcr.io/acme/api:1.41.0", size: "1.2GB" },
    { name: "sha256:0b0b", size: "700MB" },
  ]);
  expect(previewItems(dfv, "container")).toEqual([
    { name: "app-migrate-1", size: "100MB" },
    { name: "old-job-1", size: "5MB" },
  ]);
  expect(previewItems(dfv, "volume")).toEqual([{ name: "old_cache", size: "1.1GB" }]);
  expect(previewItems(dfv, "builder")).toEqual([{ name: "mount / from exec /bin/sh -c npm ci", size: "3.1GB" }]);
  // System clean up (P40): stopped containers, then images, including acme/job:0.9 whose only container is stopped
  // (removed in the first step), but not api:1.42.0 (a running container uses it), then build cache. No volumes.
  expect(previewItems(dfv, "system").map((i) => i.name)).toEqual([
    "app-migrate-1",
    "old-job-1",
    "ghcr.io/acme/api:1.41.0",
    "sha256:0b0b",
    "ghcr.io/acme/job:0.9",
    "mount / from exec /bin/sh -c npm ci",
  ]);
  expect(previewItems("junk", "image")).toEqual([]);
  // A two-tag image used only by a stopped container under its second tag: it goes (matched by image id), listed
  // once with both tags, as the Images tab counts it (by id).
  const tags = JSON.stringify({
    Images: [
      { Containers: "1", ID: "sha256:abcd", Repository: "acme/tool", Tag: "1.0", Size: "50MB" },
      { Containers: "1", ID: "sha256:abcd", Repository: "acme/tool", Tag: "stable", Size: "50MB" },
    ],
    Containers: [{ Names: "tool-run", Image: "acme/tool:stable", State: "exited", Size: "1MB" }],
  });
  expect(previewItems(tags, "system").map((i) => i.name)).toEqual(["tool-run", "acme/tool:1.0, acme/tool:stable"]);
  expect(previewItems(tags, "image")).toEqual([]);
  // An unused two-tag image is one image to remove, of its size once.
  const unusedTags = JSON.stringify({
    Images: [
      { Containers: "0", ID: "sha256:3c1f", Repository: "ghcr.io/acme/api", Tag: "1.41.2", Size: "398MB" },
      { Containers: "0", ID: "sha256:3c1f", Repository: "ghcr.io/acme/api", Tag: "stable", Size: "398MB" },
    ],
  });
  expect(previewItems(unusedTags, "image")).toEqual([
    { name: "ghcr.io/acme/api:1.41.2, ghcr.io/acme/api:stable", size: "398MB" },
  ]);
});

it("inspect: the backend's projection (P55) is shown as is, env as names, remote text escaped", () => {
  const d = parseInspect(inspect);
  expect(d?.env).toEqual(["NODE_ENV", "DATABASE_URL", "QUEUE_CONCURRENCY"]);
  expect(d?.text).toContain('"NODE_ENV=••••••••"');
  const odd = inspect
    .replace('"/app-worker-1"', '"/w\\u001b[31m\\u202eevil"')
    .replace('"node","worker.js"', '"node","\\u001b]0;t\\u0007x.js"');
  const e = parseInspect(odd);
  expect(e?.text).toContain("\\u202eevil");
  expect(e?.text).not.toContain("\u202e");
  expect(e?.command).toBe("node x.js");
  expect(JSON.parse(d?.text ?? "{}")).toMatchObject({
    Name: "/app-worker-1",
    Config: { Cmd: ["node", "worker.js"], WorkingDir: "/app" },
    Mounts: [{ Source: "/var/lib/docker/volumes/app_uploads/_data", Destination: "/data", Mode: "z" }],
    NetworkSettings: { Networks: { app_default: { IPAddress: "172.20.0.4" } } },
  });
  expect(d).toMatchObject({ restarts: 0, restart: "unless-stopped", command: "node worker.js" });
  expect(d?.networks).toBe("app_default (172.20.0.4)");
  expect(d?.mounts).toBe("app_uploads → /data");
  expect(parseInspect("Error: No such object")).toBeNull();
});

it("open shell input: only a listed prefix and a valid id, quoted", () => {
  expect(shellInput("sudo -n docker", "a71e09c4d2f8")).toBe("sudo -n docker exec -it 'a71e09c4d2f8' sh\n");
  expect(shellInput("docker; id", "a71e")).toBeNull();
  expect(shellInput("docker", "x'; id #")).toBeNull();
  expect(shellInput("docker", "-it")).toBeNull();
});

it("stats are shown through remoteText (ui-b I3)", () => {
  const s = parseStats('{"ID":"a1","CPUPerc":"1%","MemUsage":"5MiB / 1GiB","NetIO":"1kB\\u001b[31m\\u202e / 2kB"}');
  expect(s.get("a1")?.net).toBe("1kB\\u202e / 2kB");
});
