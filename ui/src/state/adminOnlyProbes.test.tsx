import { act, render, screen, waitFor } from "@testing-library/react";
import { expect, it, vi } from "vitest";

const RULE = "Only admins can add, change or remove keys and passwords in this vault.";
vi.mock("../bindings", () => ({
  commands: new Proxy(
    {
      adminOnlyProbe: vi.fn(async (): Promise<string | null> => RULE),
      listVaults: vi.fn(async () => [{ id: "t1", name: "Team", role: "member", admin_only_secrets: true }]),
    } as Record<string, unknown>,
    { get: (t: Record<string, unknown>, k: string) => t[k] ?? (async () => []) },
  ),
}));
import { commands } from "../bindings";
import { useAdminOnlyProbes, useHosts } from "./hosts";

function Probe() {
  const [why] = useAdminOnlyProbes("t1", [{ type: "DeleteHosts", ids: ["h1"] }]);
  return <p>{why ?? "allowed"}</p>;
}

it("a probe's answer is asked again after a sync or grant changes the vault (round 2 M-2)", async () => {
  const team = [{ id: "t1", name: "Team", role: "member", admin_only_secrets: true }] as never;
  useHosts.setState({ vaults: team });
  render(<Probe />);
  expect(await screen.findByText(RULE)).toBeInTheDocument();
  // A grant arrives: core now allows it. The refresh after the sync asks again.
  vi.mocked(commands.adminOnlyProbe).mockResolvedValue(null);
  await act(() => useHosts.getState().refresh());
  await waitFor(() => expect(screen.getByText("allowed")).toBeInTheDocument());
});
