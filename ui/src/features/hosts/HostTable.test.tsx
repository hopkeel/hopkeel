import { fireEvent, render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { expect, it, vi } from "vitest";
import type { HostSummary } from "../../bindings";
import { HostTable } from "./HostTable";

const h = (id: string, chain: string[] = []): HostSummary => ({
  id,
  label: id,
  folder: ["prod"],
  hostname: `10.0.0.${id.length}`,
  port: 22,
  tags: ["pg"],
  chain_labels: chain,
  username: null,
  identity: null,
  auth: null,
  terminal: null,
});
const hosts = [h("a", ["bastion1", "bastion2"]), h("b"), h("c"), h("d")];
const noop = () => {};
const props = {
  hosts,
  view: "list" as const,
  connected: new Set<string>(),
  onEdit: noop,
  onDuplicate: noop,
  onMove: noop,
  onDelete: noop,
  onAddTag: noop,
};

it("HostTable Enter on focused row calls open(hostId)", async () => {
  const onOpen = vi.fn();
  render(<HostTable {...props} onOpen={onOpen} />);
  expect(screen.getByText("bastion1 › bastion2 › 10.0.0.1")).toBeInTheDocument();
  const row = screen.getByRole("row", { name: /^b\b/ });
  row.focus();
  await userEvent.keyboard("{Enter}");
  expect(onOpen).toHaveBeenCalledWith("b");
});

it("HostTable shift-click selects range and shows selection bar", async () => {
  render(<HostTable {...props} onOpen={noop} />);
  expect(screen.queryByRole("toolbar", { name: /selection/i })).toBeNull();
  fireEvent.click(screen.getByRole("row", { name: /^a\b/ }));
  fireEvent.click(screen.getByRole("row", { name: /^c\b/ }), { shiftKey: true });
  for (const n of ["a", "b", "c"])
    expect(screen.getByRole("row", { name: new RegExp(`^${n}\\b`) })).toHaveAttribute("aria-selected", "true");
  expect(screen.getByRole("row", { name: /^d\b/ })).toHaveAttribute("aria-selected", "false");
  const bar = screen.getByRole("toolbar", { name: /selection/i });
  expect(within(bar).getByText("3 hosts selected")).toBeInTheDocument();
  expect(within(bar).getByRole("button", { name: "Connect all" })).toBeInTheDocument();
});
