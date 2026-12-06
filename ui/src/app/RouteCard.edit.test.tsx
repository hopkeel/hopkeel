// The route card edits what it shows (owner, 2026-12-05): each jump host and the destination, and the identity
// line. Reached by pointer (the card stays while the pointer crosses into it) and by keyboard (ArrowDown from a top
// tab, ArrowRight from a left row; Esc goes back to the tab).
import { fireEvent, render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, expect, it, vi } from "vitest";

vi.mock("../features/terminal/TerminalView", () => ({ TerminalView: () => null }));
vi.mock("../features/hosts/HostsTab", () => ({ HostsTab: () => null }));
vi.mock("../features/hosts/Keychain", () => ({ Keychain: () => null }));
vi.mock("../features/hosts/EditorFlyover", () => ({ EditorFlyover: () => null }));
import type { VaultSummaryDto } from "../bindings";
import { host } from "../extensions/testManifest";
import { useHosts } from "../state/hosts";
import { useSessions } from "../state/sessions";
import { setSetting } from "../state/tabs";
import { setActive, useUi } from "../state/ui";
import { Shell } from "./App";

const vault = (id: string, read_only = false) =>
  // why: only id, role, read_only and the menu's state words matter here
  ({
    id,
    name: id,
    role: "owner",
    read_only,
    state: { type: "UpToDate" },
    joining: null,
    attention: null,
  }) as VaultSummaryDto;
const card = () => screen.getByRole("group", { name: "Route" });

let multi = "",
  direct = "";
beforeEach(() => {
  localStorage.clear();
  setSetting({ tabMode: "top", barCollapsed: false, expandOnHover: false, groupByVault: false });
  useHosts.setState({
    hosts: [
      host({
        id: "db",
        label: "db-host",
        chain_labels: ["bastion"],
        chain_ids: ["bas"],
        identity: "ops",
        identity_id: "i1",
      }),
      host({ id: "bas", label: "bastion" }),
      host({ id: "edge", label: "edge" }),
    ],
    identities: [{ id: "i1", label: "ops", username: "ops", auth_type: "agent", vault_id: "v" }],
    vaults: [vault("v")],
    navVault: null,
  });
  useUi.setState({ editor: null, editorDirty: null, discardAsk: null, editorGone: null });
  useSessions.setState({ sessions: {} });
  const s = useSessions.getState();
  multi = s.open({ hostId: "db" }, "db-host");
  s.applyEvent(multi, { type: "Progress", data: { hop_index: 0, label: "bastion", state: { type: "Up" } } });
  s.applyEvent(multi, { type: "Progress", data: { hop_index: 1, label: "db-host", state: { type: "Up" } } });
  s.markUp(multi, "b1");
  direct = s.open({ hostId: "edge" }, "edge");
  s.markUp(direct, "b2");
  setActive("hosts");
});

it("each hop, the destination and the identity line open their editors", async () => {
  render(<Shell />);
  await userEvent.hover(screen.getByRole("tab", { name: /db-host/ }));
  expect(card()).toHaveTextContent("Signs in as ops");
  await userEvent.click(within(card()).getByRole("button", { name: "Edit bastion…" }));
  expect(useUi.getState().editor).toEqual({ kind: "host", id: "bas", folder: [] });
  await userEvent.hover(screen.getByRole("tab", { name: /db-host/ }));
  await userEvent.click(within(card()).getByRole("button", { name: "Edit db-host…" }));
  expect(useUi.getState().editor).toEqual({ kind: "host", id: "db", folder: [] });
  await userEvent.hover(screen.getByRole("tab", { name: /db-host/ }));
  await userEvent.click(within(card()).getByRole("button", { name: "Edit identity ops…" }));
  expect(useUi.getState().editor).toEqual({ kind: "identity", id: "i1" });
});

it("a direct connection's status line edits its host", async () => {
  render(<Shell />);
  await userEvent.hover(screen.getByRole("tab", { name: /edge/ }));
  expect(card().textContent).toBe("Connected · direct");
  await userEvent.click(within(card()).getByRole("button", { name: "Edit edge…" }));
  expect(useUi.getState().editor).toEqual({ kind: "host", id: "edge", folder: [] });
});

it("the card stays while the pointer crosses from the tab into it, and goes when it leaves both", () => {
  render(<Shell />);
  const tab = screen.getByRole("tab", { name: /db-host/ });
  fireEvent.mouseEnter(tab);
  const el = card();
  fireEvent.mouseLeave(tab, { relatedTarget: el });
  expect(card()).toBe(el);
  fireEvent.mouseLeave(el, { relatedTarget: tab });
  expect(card()).toBe(el);
  fireEvent.mouseLeave(el, { relatedTarget: document.body });
  expect(screen.queryByRole("group", { name: "Route" })).toBeNull();
});

it("from the keyboard: ArrowDown from the tab into the card, Tab through it, Esc back to the tab", async () => {
  render(<Shell />);
  const tab = screen.getByRole("tab", { name: /db-host/ });
  await userEvent.click(tab);
  await userEvent.keyboard("{ArrowDown}");
  expect(within(card()).getByRole("button", { name: "Edit bastion…" })).toHaveFocus();
  await userEvent.tab();
  expect(within(card()).getByRole("button", { name: "Edit db-host…" })).toHaveFocus();
  await userEvent.keyboard("{Escape}");
  expect(tab).toHaveFocus();
  expect(screen.queryByRole("group", { name: "Route" })).toBeNull();
  // Enter on a pencil opens its editor.
  await userEvent.keyboard("{ArrowDown}");
  await userEvent.keyboard("{Enter}");
  expect(useUi.getState().editor).toEqual({ kind: "host", id: "bas", folder: [] });
});

it("from a left row: ArrowRight into its card", async () => {
  setSetting({ tabMode: "left" });
  render(<Shell />);
  const bar = screen.getByRole("navigation", { name: "Session tabs" });
  const row = within(bar).getByRole("tab", { name: /db-host/ });
  await userEvent.click(row);
  await userEvent.keyboard("{ArrowRight}");
  expect(within(card()).getByRole("button", { name: "Edit bastion…" })).toHaveFocus();
  await userEvent.keyboard("{Escape}");
  expect(row).toHaveFocus();
});

it("a host in a read-only vault shows no pencils; a jump host that is gone has none", async () => {
  useHosts.setState({ vaults: [vault("v", true)] });
  render(<Shell />);
  await userEvent.hover(screen.getByRole("tab", { name: /db-host/ }));
  expect(within(card()).queryByRole("button")).toBeNull();
  await userEvent.unhover(screen.getByRole("tab", { name: /db-host/ }));
  useHosts.setState((h) => ({ vaults: [vault("v")], hosts: h.hosts.filter((x) => x.id !== "bas") }));
  await userEvent.hover(screen.getByRole("tab", { name: /db-host/ }));
  expect(within(card()).queryByRole("button", { name: "Edit bastion…" })).toBeNull();
  expect(within(card()).getByRole("button", { name: "Edit db-host…" })).toBeInTheDocument();
});

it("after the route changes under the session, a jump host's row never takes the destination's pencil (review M2)", async () => {
  // db-host's jump is removed in its editor; the live session still shows bastion, then db-host.
  useHosts.setState((h) => ({
    hosts: h.hosts.map((x) => (x.id === "db" ? { ...x, chain_ids: [], chain_labels: [] } : x)),
  }));
  render(<Shell />);
  await userEvent.hover(screen.getByRole("tab", { name: /db-host/ }));
  expect(within(card()).queryByRole("button", { name: "Edit db-host…" })).toBeNull();
});

it("ArrowDown on a tab whose card has no pencil leaves a dismissed card dismissed (review M4)", async () => {
  const local = useSessions.getState().open({ local: true }, "This device");
  useSessions.getState().markUp(local, "b3");
  render(<Shell />);
  const tab = screen.getByRole("tab", { name: /This device/ });
  await userEvent.click(tab);
  await userEvent.keyboard("{Escape}");
  expect(screen.queryByRole("group", { name: "Route" })).toBeNull();
  await userEvent.keyboard("{ArrowDown}");
  expect(screen.queryByRole("group", { name: "Route" })).toBeNull();
  expect(tab).toHaveFocus();
});

it("the tab's description is the card's text only, not its pencils' names (review M6)", async () => {
  render(<Shell />);
  const tab = screen.getByRole("tab", { name: /db-host/ });
  await userEvent.hover(tab);
  expect(within(card()).getByRole("button", { name: "Edit bastion…" })).toBeInTheDocument();
  expect(tab).toHaveAccessibleDescription(/Signs in as ops/);
  expect(tab).not.toHaveAccessibleDescription(/Edit/);
  // What it points at holds no controls: a browser reads a described control's button names into the description.
  const target = document.getElementById(tab.getAttribute("aria-describedby") ?? "");
  expect(target?.querySelector("button, [tabindex]")).toBeNull();
  expect(target?.textContent).toContain("Connected through 1 jump");
});

it("the destination keeps its pencil while the route hasn't reached it: connecting, or failed at a jump host", async () => {
  const s = useSessions.getState();
  const part = s.open({ hostId: "db" }, "db-part");
  s.applyEvent(part, { type: "Progress", data: { hop_index: 0, label: "bastion", state: { type: "Connecting" } } });
  render(<Shell />);
  await userEvent.hover(screen.getByRole("tab", { name: /db-part/ }));
  expect(within(card()).getByRole("button", { name: "Edit db-host…" })).toBeInTheDocument();
  expect(within(card()).getByRole("button", { name: "Edit bastion…" })).toBeInTheDocument();
  await userEvent.unhover(screen.getByRole("tab", { name: /db-part/ }));
  s.applyEvent(part, {
    type: "Progress",
    data: { hop_index: 0, label: "bastion", state: { type: "Failed", data: "refused" } },
  });
  await userEvent.hover(screen.getByRole("tab", { name: /db-part/ }));
  expect(within(card()).getByRole("button", { name: "Edit db-host…" })).toBeInTheDocument();
  await userEvent.unhover(screen.getByRole("tab", { name: /db-part/ }));
  // Up, but the destination's progress event never arrived (the backend drops one when its queue is full).
  s.applyEvent(part, { type: "Progress", data: { hop_index: 0, label: "bastion", state: { type: "Up" } } });
  s.markUp(part, "b9");
  await userEvent.hover(screen.getByRole("tab", { name: /db-part/ }));
  expect(within(card()).getByRole("button", { name: "Edit db-host…" })).toBeInTheDocument();
});
