import { beforeEach, expect, it, vi } from "vitest";

const h = (id: string) => ({
  id,
  label: id,
  folder: [],
  hostname: id,
  port: 22,
  tags: [],
  chain_labels: [],
  chain_ids: [],
  vault_id: "v",
  totp: false,
  startup_snippet: null,
  unverified_change: null,
  unverified_waiting: 0,
  holds_secrets: false,
  username: null,
  identity: null,
  auth: null,
  terminal: null,
});
vi.mock("../bindings", () => ({
  commands: {
    listHosts: vi.fn(),
    listViews: vi.fn(async () => []),
    recentHosts: vi.fn(async () => []),
    listIdentities: vi.fn(async () => []),
    listKeys: vi.fn(async () => []),
    vaultInfo: vi.fn(async () => ({ id: "v", name: "personal" })),
    listVaults: vi.fn(async () => []),
    vaultLoadErrors: vi.fn(async () => []),
    moveHost: vi.fn(),
  },
}));
import { commands } from "../bindings";
import { bulk, useHosts } from "./hosts";

beforeEach(() => useHosts.setState({ hosts: [], views: [], error: null }));

it("refresh: a stale refresh never overwrites a newer one", async () => {
  let late!: (v: unknown) => void;
  vi.mocked(commands.listHosts)
    .mockImplementationOnce(
      () =>
        new Promise((r) => {
          late = r;
        }) as never,
    )
    .mockResolvedValueOnce([h("new")]);
  const first = useHosts.getState().refresh();
  await useHosts.getState().refresh();
  late([h("old")]);
  await first;
  expect(useHosts.getState().hosts.map((x) => x.id)).toEqual(["new"]);
});

it("refresh: one failing command keeps last good values and shows the error", async () => {
  useHosts.setState({ hosts: [h("kept")] });
  vi.mocked(commands.listHosts).mockRejectedValueOnce({ kind: "Io", message: "disk gone", details: null });
  vi.mocked(commands.listViews).mockResolvedValueOnce([{ id: "w", label: "W", query: "", vault_id: "v" }]);
  await useHosts.getState().refresh();
  const s = useHosts.getState();
  expect(s.hosts.map((x) => x.id)).toEqual(["kept"]);
  expect(s.views).toHaveLength(1);
  expect(s.error).toMatch(/disk gone/);
});

it("bulk reports which hosts failed and refreshes once", async () => {
  useHosts.setState({ hosts: [h("a"), h("b"), h("c")] });
  vi.mocked(commands.listHosts)
    .mockClear()
    .mockResolvedValue([h("a"), h("b"), h("c")]);
  const msg = await bulk(["a", "b", "c"], async (id) => {
    if (id !== "b") throw { message: "nope" };
  });
  expect(msg).toBe("2 of 3 failed: a (nope), c (nope)");
  expect(commands.listHosts).toHaveBeenCalledTimes(1);
  expect(await bulk(["a"], async () => {})).toBeNull();
});
