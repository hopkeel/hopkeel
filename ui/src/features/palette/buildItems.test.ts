import { expect, it, vi } from "vitest";
vi.mock("../../bindings", () => ({ commands: {} }));
import { buildItems } from "./CommandPalette";

const hosts = Array.from({ length: 45 }, (_, i) => ({
  id: `h${i}`,
  label: `host${i}`,
  folder: [],
  hostname: `h${i}.example`,
})) as never;
const snippets = ["a", "b", "c"].map((l) => ({ id: l, label: `snip-${l}`, body: "x" })) as never;

it("an empty query still lists snippets after 45 hosts", () => {
  const items = buildItems("", hosts, snippets);
  expect(items.length).toBeLessThanOrEqual(50);
  expect(items.filter((i) => i.id.startsWith("snippet:"))).toHaveLength(3);
});

it("a query merges all results by score before capping", () => {
  // 60 hosts that match "snip" only loosely, and one snippet that matches it tightly.
  const loose = Array.from({ length: 60 }, (_, i) => ({
    id: `l${i}`,
    label: `s${i}xxnxxixxp`,
    folder: [],
    hostname: "x.example",
  })) as never;
  const items = buildItems("snip", loose, [{ id: "t", label: "snip", body: "x" }] as never);
  expect(items).toHaveLength(50);
  // Without the merge only 40 hosts fit before the snippet.
  expect(items.filter((i) => i.id.startsWith("host:")).length).toBeGreaterThan(40);
  expect(items.some((i) => i.id === "snippet:t")).toBe(true);
});

it("the list never exceeds the cap, however many snippets or the quick row", () => {
  const many = Array.from({ length: 60 }, (_, i) => ({ id: `m${i}`, label: `u@h${i}`, body: "x" })) as never;
  const empty = buildItems("", [], many);
  expect(empty.length).toBeLessThanOrEqual(50);
  expect(empty.filter((i) => i.id.startsWith("snippet:")).length).toBeGreaterThan(0);
  expect(buildItems("u@h", [], many)).toHaveLength(50);
  const q = buildItems("u@h", [], many);
  expect(q).toHaveLength(50);
  expect(q.some((i) => i.id === "quick")).toBe(true);
});

it("a host query offers Browse files under Connect, for its best matches only", () => {
  const items = buildItems("host1", hosts);
  const i = items.findIndex((x) => x.id === "host:h1");
  expect(items[i + 1]?.label).toBe("Browse files: host1");
  expect(items.filter((x) => x.id.startsWith("files:")).length).toBe(5);
  expect(buildItems("", hosts).some((x) => x.id.startsWith("files:"))).toBe(false);
});

it("Split with host: offered for a query's best matches while a terminal tab is active, and splits that tab", async () => {
  const { useSessions } = await import("../../state/sessions");
  const { setActive } = await import("../../state/ui");
  const { leaves, treeFor } = await import("../panes/panes");
  expect(buildItems("host1", hosts).some((x) => x.id.startsWith("split:"))).toBe(false);
  const tab = useSessions.getState().open({ quick: "a@b" });
  const items = buildItems("host1", hosts);
  expect(items.filter((x) => x.id.startsWith("split:")).length).toBe(5);
  const split = items.find((x) => x.id === "split:h1");
  expect(split?.label).toBe("Split with host: host1");
  // Found by its own words too, not only by the host's.
  expect(buildItems("split with", hosts).filter((x) => x.id.startsWith("split:")).length).toBe(5);
  void split?.run();
  const t = treeFor(tab);
  const pane = t ? leaves(t)[1] : undefined;
  expect(pane && useSessions.getState().sessions[pane]).toMatchObject({ tab, hostId: "h1", title: "host1" });
  setActive("hosts");
});

const NEW = { active: 0, shared_views: [], pool: null };

it("a query finds remote desktop connections by their plain name and opens one", async () => {
  const { useRemote } = await import("../remote/store");
  const { useSessions } = await import("../../state/sessions");
  useSessions.setState({ sessions: {} });
  useRemote.setState({
    servers: [
      {
        id: "srv",
        name: "Work desktops",
        url: "https://desktops.example/",
        stay_signed_in: false,
        can_stay_signed_in: true,
        clipboard: "Off",
        state: { kind: "SignedIn", username: "ben" },
      },
    ],
    conns: {
      srv: {
        status: "loaded",
        list: [
          { id: "1", data_source: "postgresql", name: "Office RDP", protocol: "rdp", groups: ["Lab"], ...NEW },
          { id: "2", data_source: "postgresql", name: "Kiosk", protocol: "vnc", groups: [], ...NEW },
          // A pool's id is its group's: never offered as a connection.
          { id: "9", data_source: "postgresql", name: "Office pool", protocol: "rdp", groups: [], ...NEW, pool: 2 },
        ],
      },
    },
  });
  const items = buildItems("office", [] as never);
  const hit = items.find((i) => i.id === "remote:srv:postgresql:1");
  expect(hit?.label).toBe("Remote desktop: Office RDP");
  expect(items.some((i) => i.id === "remote:srv:postgresql:2")).toBe(false);
  expect(items.some((i) => i.id === "remote:srv:postgresql:9")).toBe(false);
  // An empty query lists none: they are found, not browsed, here.
  expect(buildItems("", [] as never).some((i) => i.id.startsWith("remote:"))).toBe(false);
  hit?.run();
  expect(Object.values(useSessions.getState().sessions)[0]?.target.remote?.connectionId).toBe("1");
});

it("team_vault_commands_wait_for_a_query_and_never_beat_settings_or_invite", async () => {
  await import("./commands");
  const { useHosts } = await import("../../state/hosts");
  const { vaultSummary } = await import("../../test/fixtures");
  useHosts.setState({
    vaults: [
      vaultSummary({ id: "p", name: "Personal", role: "owner" }),
      vaultSummary({ id: "t1" }),
      vaultSummary({ id: "t2", name: "Ops" }),
    ],
  });
  expect(buildItems("", [], []).some((i) => i.section !== "Actions")).toBe(false);
  expect(buildItems("settings", [], [])[0]?.label).toBe("Settings");
  const invite = buildItems("invite", [], []).map((i) => i.section);
  expect(invite.indexOf("Members")).toBeGreaterThan(-1);
  expect(invite.indexOf("Members")).toBeLessThan(invite.indexOf("Vaults"));
  expect(buildItems("recovery", [], [])[0]?.label).toBe("Recovery key…");
});
