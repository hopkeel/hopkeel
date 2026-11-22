import { beforeEach, expect, it, vi } from "vitest";

vi.mock("../../../bindings", () => ({
  commands: {
    listConflicts: vi.fn(async () => [
      { path: "hosts/prod/databases/db-1.toml", label: "db-1", host_id: "h1" },
      { path: "hosts/web.toml", label: "web", host_id: "h2" },
    ]),
  },
}));
import { onShowInHosts } from "../../hosts/reveal";
import { useUi } from "../../../state/ui";
import { folderOf, loadConflicts, openResolve, useConflicts } from "./store";

beforeEach(() => {
  useConflicts.setState({ byVault: {}, status: "" });
  useUi.setState({ editor: null, active: "tool:vault" });
});

it("Resolve… shows the first conflicted host's folder in Hosts and opens its flyover", async () => {
  const shown = vi.fn();
  const off = onShowInHosts(shown);
  await openResolve("t1");
  off();
  expect(useUi.getState().active).toBe("hosts");
  expect(shown).toHaveBeenCalledWith("t1", ["prod", "databases"]);
  expect(useUi.getState().editor).toEqual({ kind: "conflict", vaultId: "t1", path: "hosts/prod/databases/db-1.toml" });
  expect(useConflicts.getState().byVault.t1?.map((c) => c.host_id)).toEqual(["h1", "h2"]);
  expect(folderOf("hosts/web.toml")).toEqual([]);
});

it("an older list answer arriving after a newer one is dropped: a resolved host's icon doesn't come back", async () => {
  const { commands } = await import("../../../bindings");
  let late: (v: unknown) => void = () => {};
  vi.mocked(commands.listConflicts)
    .mockImplementationOnce(() => new Promise((r) => (late = r)) as never)
    .mockResolvedValueOnce([]);
  const old = loadConflicts("t1");
  await loadConflicts("t1");
  late([{ path: "hosts/web.toml", label: "web", host_id: "h2" }]);
  await old;
  expect(useConflicts.getState().byVault.t1).toEqual([]);
});
