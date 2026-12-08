import { beforeEach, expect, it, vi } from "vitest";
import { useToasts } from "../../app/toast";

vi.mock("../../bindings", () => ({
  commands: {
    moveHost: vi.fn(async () => null),
    moveFolder: vi.fn(async () => null),
    renameFolder: vi.fn(async () => null),
  },
}));
import { commands } from "../../bindings";
import { useHosts } from "../../state/hosts";
import { moveFolderTo, moveHostsTo, renameFolderTo } from "./moves";

const toastTexts = () => useToasts.getState().list.map((t) => t.text);
const host = (id: string) => ({ id, label: id, folder: ["prod"], vault_id: "v" });
const ids = ["web-1", "web-2", "web-3", "web-4", "web-5"];
const taken = { kind: "NameTaken", message: "staging/db already exists", details: null };

beforeEach(() => {
  useToasts.setState({ list: [] });
  vi.mocked(commands.moveHost).mockReset().mockResolvedValue(null);
  useHosts.setState({
    vault: { id: "v", name: "personal" },
    vaults: [],
    hosts: ids.map(host) as never,
    views: [],
    refresh: async () => {},
  });
});

it("a partial host move names only the hosts that failed", async () => {
  vi.mocked(commands.moveHost).mockImplementation(async (id) => {
    if (id === "web-2" || id === "web-4") throw { kind: "Io", message: "disk full", details: null };
    return null;
  });
  await moveHostsTo(ids, ["staging"]);
  expect(toastTexts()).toEqual(["Moved 3 of 5; couldn't move web-2 and web-4: disk full"]);
});

it("a host move names three, then the rest as a count", async () => {
  await moveHostsTo(ids, ["staging"]);
  expect(toastTexts()).toEqual(["Moved web-1, web-2 and 3 more to staging"]);
});

it("a rename to a taken name stays inline; a drag onto one still toasts, as it has no field", async () => {
  vi.mocked(commands.renameFolder).mockRejectedValueOnce(taken);
  expect((await renameFolderTo(["db"], "staging")).msg).toBe("staging/db already exists");
  expect(toastTexts()).toEqual([]);
  vi.mocked(commands.moveFolder).mockRejectedValueOnce(taken);
  expect((await moveFolderTo(["db"], ["staging"])).msg).toBe("staging/db already exists");
  expect(toastTexts()).toEqual(["Couldn't move db: staging/db already exists"]);
});
