import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { expect, it, vi } from "vitest";
import type { HostSummary } from "../../bindings";
import { useState } from "react";
import { Modal } from "./common";
import { HostTable } from "./HostTable";
import { useTunnels } from "../tunnels/store";
import { row as tunnelRow } from "../tunnels/testRows";

const h = (id: string, chain: string[] = []): HostSummary => ({
  id,
  label: id,
  folder: ["prod"],
  hostname: `10.0.0.${id.length}`,
  port: 22,
  tags: ["pg"],
  chain_labels: chain,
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
const hosts = [h("a", ["bastion1", "bastion2"]), h("b"), h("c"), h("d")];
const noop = () => {};
const props = {
  hosts,
  view: "list" as const,
  connected: new Set<string>(),
  onEdit: noop,
  onDuplicate: noop,
  onDelete: noop,
  onAddTag: noop,
  onExport: noop,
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

it("row menu: right-click and the ContextMenu key open it, Esc returns focus to ⋯, items fire on Enter", async () => {
  const onEdit = vi.fn();
  render(<HostTable {...props} onOpen={noop} onEdit={onEdit} />);
  const row = screen.getByRole("row", { name: /^b\b/ });
  const more = screen.getByRole("button", { name: "Actions for b" });
  // Right-click opens it; Esc returns to ⋯, not to the focused row.
  row.focus();
  fireEvent.contextMenu(row);
  await screen.findByRole("menu");
  await userEvent.keyboard("{Escape}");
  await waitFor(() => expect(screen.queryByRole("menu")).toBeNull());
  await waitFor(() => expect(more).toHaveFocus());

  row.focus();
  await userEvent.keyboard("{ContextMenu}");
  const first = await screen.findByRole("menuitem", { name: "Connect" });
  await waitFor(() => expect(first).toHaveFocus());
  await userEvent.keyboard("{Escape}");
  await waitFor(() => expect(screen.queryByRole("menu")).toBeNull());
  await waitFor(() => expect(more).toHaveFocus());

  await userEvent.click(more);
  await screen.findByRole("menu");
  await userEvent.keyboard("{ArrowDown}{ArrowDown}{Enter}");
  expect(onEdit).toHaveBeenCalledWith("b");
});

it("row menu: Edit opens a dialog and its initial focus stays there, not on ⋯", async () => {
  function Harness() {
    const [editing, setEditing] = useState<string | null>(null);
    return (
      <>
        <HostTable {...props} onOpen={noop} onEdit={setEditing} />
        {editing && (
          <Modal title={`Edit ${editing}`} onClose={() => setEditing(null)}>
            <input aria-label="Label" />
          </Modal>
        )}
      </>
    );
  }
  render(<Harness />);
  const more = screen.getByRole("button", { name: "Actions for b" });
  for (const open of ["click", "keyboard"] as const) {
    if (open === "click") {
      await userEvent.click(more);
      await userEvent.click(await screen.findByRole("menuitem", { name: "Edit…" }));
    } else {
      more.focus();
      await userEvent.keyboard("{Enter}");
      await screen.findByRole("menu");
      await userEvent.keyboard("{ArrowDown}{Enter}"); // Connect is highlighted on open; ArrowDown → Edit
    }
    const field = await screen.findByRole("textbox", { name: "Label" });
    await waitFor(() => expect(field).toHaveFocus());
    await new Promise((r) => setTimeout(r, 100)); // past every queued return-focus microtask, timer and frame
    expect(field).toHaveFocus();
    await userEvent.keyboard("{Escape}");
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
  }
});

it("a host row shows how many of its tunnels run", () => {
  useTunnels.setState({
    rows: [
      tunnelRow({ id: "t1", host_id: "b", state: "up" }),
      tunnelRow({ id: "t2", host_id: "b", state: "up" }),
      tunnelRow({ id: "t3", host_id: "c", state: "stopped" }),
    ],
  });
  render(<HostTable {...props} onOpen={noop} />);
  expect(within(screen.getByRole("row", { name: /^b\b/ })).getByTitle("2 tunnels running")).toHaveTextContent("⇄ 2");
  expect(within(screen.getByRole("row", { name: /^c\b/ })).queryByTitle(/tunnels? running/)).toBeNull();
  useTunnels.setState({ rows: [] });
});

it("an open ⋯ menu elsewhere (a file row's) closes when a host row's context menu opens: one menu, at the pointer", async () => {
  const { FileList } = await import("../files/FileList");
  const file = { name: "f.txt", path: "/f.txt", kind: { type: "File" }, size: 1, mtime: null, mode: 0o644 } as const;
  render(
    <>
      <FileList entries={[file]} focusRef={{ current: false }} onOpen={noop} onUp={noop} onAction={noop} />
      <HostTable {...props} onOpen={noop} />
    </>,
  );
  await userEvent.click(screen.getByRole("button", { name: /f\.txt/ }));
  await screen.findByRole("menuitem", { name: "Download" });
  fireEvent.contextMenu(screen.getByRole("row", { name: /^b\b/ }), { clientX: 200, clientY: 100 });
  await waitFor(() => expect(screen.queryByRole("menuitem", { name: "Download" })).toBeNull());
  expect(screen.getByRole("menuitem", { name: "Connect" })).toBeInTheDocument();
  expect(screen.getAllByRole("menu").filter((m) => !m.hasAttribute("data-closed"))).toHaveLength(1);
});

it("a host waiting for a conflict's resolution shows the conflict icon", async () => {
  const { useConflicts } = await import("../vaults/conflicts/store");
  useConflicts.setState({ byVault: { v: [{ path: "hosts/prod/b.toml", label: "b", host_id: "b" }] }, status: "" });
  render(<HostTable {...props} onOpen={noop} />);
  const b = screen.getByRole("row", { name: /^b\b/ });
  expect(b).toHaveAccessibleName(/conflict waits$/);
  expect(within(b).getByRole("img", { name: "Conflict" })).toBeInTheDocument();
  expect(within(screen.getByRole("row", { name: /^c\b/ })).queryByRole("img", { name: "Conflict" })).toBeNull();
  useConflicts.setState({ byVault: {} });
});

it("a host an unverified change waits on shows the shield; its tooltip opens on focus and Enter there connects nothing", async () => {
  const text =
    "A newer version, not signed by a member: address set to 10.20.1.50. Hopkeel keeps using the trusted version. Review in Platform team › Changes.";
  const onOpen = vi.fn();
  render(
    <HostTable
      {...props}
      hosts={[{ ...h("a"), unverified_change: text, unverified_waiting: 1 }, h("b")]}
      onOpen={onOpen}
    />,
  );
  const a = screen.getByRole("row", { name: /^a\b/ });
  expect(a).toHaveAccessibleName(/unverified change waiting$/);
  const badge = within(a).getByRole("button", { name: "Unverified change waiting" });
  expect(badge).toHaveAccessibleDescription(text);
  expect(within(screen.getByRole("row", { name: /^b\b/ })).queryByRole("button", { name: /unverified/i })).toBeNull();
  badge.focus();
  await act(async () => {});
  expect(await screen.findByRole("tooltip")).toHaveTextContent(`Unverified change waiting${text}`);
  await userEvent.keyboard("{Enter}");
  expect(onOpen).not.toHaveBeenCalled();
  // A click on the shield stays with the shield: the row doesn't become current by it.
  await userEvent.click(badge);
  expect(a).not.toHaveAttribute("aria-current");
});

it("the tile view shows the same shield", () => {
  render(
    <HostTable
      {...props}
      view="grid"
      hosts={[{ ...h("a"), unverified_change: "A newer version…", unverified_waiting: 1 }, h("b")]}
      onOpen={noop}
    />,
  );
  const a = screen.getByRole("row", { name: /^a\b/ });
  expect(within(a).getByRole("button", { name: "Unverified change waiting" })).toHaveAccessibleDescription(
    "A newer version…",
  );
  expect(within(screen.getByRole("row", { name: /^b\b/ })).queryByRole("button", { name: /unverified/i })).toBeNull();
});
