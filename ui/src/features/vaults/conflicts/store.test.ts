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
import { folderOf, openResolve, useConflicts } from "./store";

beforeEach(() => {
  useConflicts.setState({ byVault: {}, status: null });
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
