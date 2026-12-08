import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { beforeEach, expect, it, vi } from "vitest";
import { useToasts } from "../../app/toast";
const toastTexts = () => useToasts.getState().list.map((t) => t.text);
beforeEach(() => useToasts.setState({ list: [] }));

vi.mock("../../bindings", () => ({
  commands: {
    moveHost: vi.fn(async () => null),
    moveFolder: vi.fn(async () => null),
    listHosts: vi.fn(async () => []),
  },
}));
import { commands } from "../../bindings";
import { useHosts } from "../../state/hosts";
import { FolderTree } from "./FolderTree";
import { FOLDER_MIME, guardExternalDrops } from "./HostTable";

const h = (id: string, folder: string[]) => ({
  id,
  label: id,
  folder,
  hostname: id,
  port: 22,
  tags: [],
  chain_labels: [],
  chain_ids: [],
  vault_id: "v",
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
  vi.mocked(commands.moveFolder).mockReset().mockResolvedValue(null);
  useHosts.setState({
    vault: { id: "v", name: "personal" },
    hosts: [h("a", ["prod", "db"]), h("b", ["staging"])],
    views: [],
    dragging: [],
    refresh: async () => {},
  });
});

const fakeTransfer = () => {
  const d: Record<string, string> = {};
  return {
    setData: (k: string, v: string) => void (d[k] = v),
    getData: (k: string) => d[k] ?? "",
    get types() {
      return Object.keys(d);
    },
    effectAllowed: "",
  };
};

it("drag folder onto folder calls moveFolder", async () => {
  vi.mocked(commands.moveFolder).mockClear();
  render(<FolderTree {...props} sel={{ kind: "folder", path: [] }} />);
  const prod = screen.getByRole("treeitem", { name: /^prod/ });
  expect(prod).toHaveAttribute("draggable", "true");
  const dataTransfer = fakeTransfer();
  fireEvent.dragStart(prod, { dataTransfer });
  fireEvent.drop(screen.getByRole("treeitem", { name: /^staging/ }), { dataTransfer });
  await waitFor(() => expect(commands.moveFolder).toHaveBeenCalledWith("v", ["prod"], ["staging"]));
  expect(commands.moveHost).not.toHaveBeenCalled();
  await waitFor(() => expect(toastTexts()).toContain("Moved prod to staging"));
});

it("a folder move the vault refuses toasts what failed", async () => {
  vi.mocked(commands.moveFolder).mockRejectedValueOnce({ kind: "Io", message: "vault is read-only", details: null });
  render(<FolderTree {...props} sel={{ kind: "folder", path: [] }} />);
  const dataTransfer = fakeTransfer();
  fireEvent.dragStart(screen.getByRole("treeitem", { name: /^prod/ }), { dataTransfer });
  fireEvent.drop(screen.getByRole("treeitem", { name: /^staging/ }), { dataTransfer });
  await waitFor(() => expect(toastTexts()).toContain("Couldn't move prod: vault is read-only"));
});

const dragged = (path: string[]) => {
  const dataTransfer = fakeTransfer();
  fireEvent.dragStart(screen.getByRole("treeitem", { name: new RegExp(`^${path[path.length - 1]}`) }), {
    dataTransfer,
  });
  return dataTransfer;
};

it("a folder dragged to the top level moves there", async () => {
  render(<FolderTree {...props} sel={{ kind: "folder", path: [] }} />);
  const dataTransfer = fakeTransfer();
  fireEvent.dragStart(screen.getByRole("treeitem", { name: /^db/ }), { dataTransfer });
  fireEvent.drop(screen.getByRole("treeitem", { name: /^All hosts/ }), { dataTransfer });
  await waitFor(() => expect(commands.moveFolder).toHaveBeenCalledWith("v", ["prod", "db"], []));
  await waitFor(() => expect(toastTexts()).toContain("Moved db to the top level"));
});

it("a folder cannot be dropped on itself or a descendant, and dropping on its parent does nothing", () => {
  render(<FolderTree {...props} sel={{ kind: "folder", path: [] }} />);
  const dataTransfer = dragged(["prod"]);
  for (const name of [/^prod/, /^db/]) {
    const t = screen.getByRole("treeitem", { name });
    expect(fireEvent.dragOver(t, { dataTransfer })).toBe(true); // not prevented: no drop allowed
    fireEvent.drop(t, { dataTransfer });
  }
  expect(fireEvent.dragOver(screen.getByRole("treeitem", { name: /^staging/ }), { dataTransfer })).toBe(false);
  fireEvent.drop(screen.getByRole("treeitem", { name: /^All hosts/ }), { dataTransfer }); // its parent
  expect(commands.moveFolder).not.toHaveBeenCalled();
});

it("a malformed folder payload is ignored", () => {
  render(<FolderTree {...props} sel={{ kind: "folder", path: [] }} />);
  const dataTransfer = fakeTransfer();
  dataTransfer.setData(FOLDER_MIME, "{nope");
  fireEvent.drop(screen.getByRole("treeitem", { name: /^staging/ }), { dataTransfer });
  expect(commands.moveFolder).not.toHaveBeenCalled();
});

it("a view that filters on the old path is named in the notice", async () => {
  useHosts.setState({ views: [{ id: "v1", label: "Prod only", query: "folder:prod #x", vault_id: "v" }] });
  const onError = vi.fn();
  render(<FolderTree {...props} onError={onError} sel={{ kind: "folder", path: [] }} />);
  const dataTransfer = dragged(["prod"]);
  fireEvent.drop(screen.getByRole("treeitem", { name: /^staging/ }), { dataTransfer });
  await waitFor(() => expect(onError).toHaveBeenCalledWith(expect.stringContaining("Prod only")));
});

it("a folder with nothing stored in it moves as a rename in the tab", async () => {
  vi.mocked(commands.moveFolder).mockRejectedValue({ kind: "NotFound", message: "prod", details: null });
  const onFolderMoved = vi.fn();
  render(<FolderTree {...props} onFolderMoved={onFolderMoved} sel={{ kind: "folder", path: [] }} />);
  const dataTransfer = dragged(["prod"]);
  fireEvent.drop(screen.getByRole("treeitem", { name: /^staging/ }), { dataTransfer });
  await waitFor(() => expect(onFolderMoved).toHaveBeenCalledWith(["prod"], ["staging", "prod"]));
});

it("a rejected move shows the error and reloads", async () => {
  vi.mocked(commands.moveFolder).mockRejectedValue({ kind: "Conflict", message: "exists", details: null });
  const onError = vi.fn();
  const refresh = vi.fn(async () => {});
  useHosts.setState({ refresh });
  render(<FolderTree {...props} onError={onError} sel={{ kind: "folder", path: [] }} />);
  fireEvent.drop(screen.getByRole("treeitem", { name: /^staging/ }), { dataTransfer: (() => dragged(["prod"]))() });
  await waitFor(() => expect(onError).toHaveBeenCalledWith("exists"));
  expect(refresh).toHaveBeenCalled();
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

it("folder rows show the folder glyph (P69); saved views and All hosts do not", () => {
  useHosts.setState({ views: [{ id: "v1", label: "Prod boxes", query: "tag:prod", vault_id: "v" }] });
  render(<FolderTree {...props} sel={{ kind: "folder", path: [] }} />);
  for (const name of [/^prod/, /^db/, /^staging/]) {
    const svg = screen.getByRole("treeitem", { name }).querySelector("svg.ti-folder");
    expect(svg).toHaveAttribute("aria-hidden", "true");
    expect(svg).toHaveAttribute("width", "14");
  }
  for (const name of [/^Recent/, /^Connected/, /^All hosts/, /^Prod boxes/])
    expect(screen.getByRole("treeitem", { name }).querySelector("svg")).toBeNull();
});
