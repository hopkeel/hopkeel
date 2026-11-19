import { fireEvent, render, screen } from "@testing-library/react";
import { beforeEach, expect, it, vi } from "vitest";

vi.mock("../../bindings", () => ({
  commands: { moveHost: vi.fn(async () => null), listHosts: vi.fn(async () => []) },
}));
import { commands } from "../../bindings";
import { useHosts } from "../../state/hosts";
import { FolderTree } from "./FolderTree";
import { guardExternalDrops } from "./HostTable";

const h = (id: string, folder: string[]) => ({
  id,
  label: id,
  folder,
  hostname: id,
  port: 22,
  tags: [],
  chain_labels: [],
  totp: false,
  startup_snippet: null,
  username: null,
  identity: null,
  auth: null,
  terminal: null,
});
const props = {
  connectedCount: 0,
  extraFolders: [],
  onNewView: () => {},
  onOpenKeychain: () => {},
  onError: () => {},
  onSelect: () => {},
};
beforeEach(() => {
  vi.mocked(commands.moveHost).mockClear();
  useHosts.setState({ hosts: [h("a", ["prod", "db"]), h("b", ["staging"])], views: [], dragging: [] });
});

it("folder treeitems are not draggable and dropping a folder payload does nothing", () => {
  render(<FolderTree {...props} sel={{ kind: "folder", path: [] }} />);
  const prod = screen.getByRole("treeitem", { name: /^prod/ });
  expect(prod).not.toHaveAttribute("draggable", "true");
  fireEvent.dragStart(prod);
  const staging = screen.getByRole("treeitem", { name: /^staging/ });
  fireEvent.dragOver(staging);
  fireEvent.drop(staging);
  expect(commands.moveHost).not.toHaveBeenCalled();
});

it("tab stop falls back to the first treeitem when the selected one disappears", () => {
  const { rerender } = render(<FolderTree {...props} sel={{ kind: "folder", path: ["staging"] }} />);
  expect(screen.getByRole("treeitem", { name: /^staging/ })).toHaveAttribute("tabindex", "0");
  useHosts.setState({ hosts: [h("a", ["prod", "db"])] });
  rerender(<FolderTree {...props} sel={{ kind: "folder", path: ["staging"] }} />);
  expect(screen.getByRole("treeitem", { name: /^Recent/ })).toHaveAttribute("tabindex", "0");
});

it("external drops are blocked at the document so files never navigate the webview", () => {
  const stop = guardExternalDrops(document);
  for (const type of ["dragover", "drop"]) {
    const e = new Event(type, { cancelable: true, bubbles: true });
    document.body.dispatchEvent(e);
    expect(e.defaultPrevented).toBe(true);
  }
  stop();
});

it("only the Files drop zone lets an OS drag through, and only while over it", () => {
  const stop = guardExternalDrops(document);
  const zone = document.createElement("div");
  zone.setAttribute("data-os-drop", "");
  const inner = zone.appendChild(document.createElement("span"));
  document.body.append(zone);
  const over = (el: Element) => {
    const dt = { types: ["Files"], dropEffect: "move" };
    const e = Object.assign(new Event("dragover", { cancelable: true, bubbles: true }), { dataTransfer: dt });
    el.dispatchEvent(e);
    return [e.defaultPrevented, dt.dropEffect];
  };
  expect(over(inner)).toEqual([true, "copy"]);
  expect(over(document.body)).toEqual([true, "none"]);
  zone.remove();
  stop();
});
