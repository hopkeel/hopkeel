import { act, fireEvent, render, screen, within } from "@testing-library/react";
import { beforeEach, expect, it, vi } from "vitest";
import { Tabs } from "../../app/Tabs";
import type { HostSummary, OsInfoDto } from "../../bindings";
import { useHosts } from "../../state/hosts";
import { useSessions } from "../../state/sessions";
import { HostTable } from "../hosts/HostTable";
import { Rail } from "../rail/Rail";
import { detectedWhen } from "../rail/builtin";
import { useRailPrefs } from "../rail/prefs";
import { useUi } from "../../state/ui";
import { MARKS } from "./marks";
import { rememberOs, useOsCache } from "./osCache";

const UBUNTU: OsInfoDto = {
  id: "ubuntu",
  id_like: ["debian"],
  pretty: "Ubuntu 24.04 LTS",
  kernel: "Linux 6.8",
  arch: "x86_64",
};
const host = (id: string, label: string): HostSummary => ({
  id,
  label,
  folder: [],
  hostname: "10.0.4.12",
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
const noop = () => {};
const tabs = () => render(<Tabs active="hosts" onSelect={noop} onClose={noop} />);
const s = () => useSessions.getState();

beforeEach(() => {
  localStorage.clear();
  useSessions.setState({ sessions: {} });
  useOsCache.setState({ entries: {} });
  useHosts.setState({ hosts: [host("h1", "prod-db")], loaded: false });
  useUi.setState({ railOpen: true, cardsOpen: null, active: "hosts" });
  useRailPrefs.setState({ collapsed: {}, order: [], hidden: {} });
});

it("tabs: an unknown OS keeps the plain status dot and today's name", () => {
  const id = s().open({ quick: "a@b" });
  // Detected, but nothing the lookup knows: still the plain dot, no "?" glyph.
  act(() => s().applyEvent(id, { type: "OsDetected", data: { ...UBUNTU, id: "", id_like: [], kernel: "SunOS 5.11" } }));
  tabs();
  const tab = screen.getByRole("tab", { name: "Connecting a@b" });
  expect(tab.querySelector(".osg")).toBeNull();
  expect(tab.querySelector(".dot")).toHaveAttribute("data-state", "connecting");
});

it("tabs: a detected OS replaces the dot, the state rides on it as an A-07 badge, and the name says both", () => {
  const id = s().open({ quick: "deploy@10.0.4.12" }, "prod-db");
  act(() => s().applyEvent(id, { type: "OsDetected", data: UBUNTU }));
  tabs();
  const tab = screen.getByRole("tab", { name: "prod-db, Ubuntu 24.04 LTS, connecting" });
  const mark = within(tab).getByRole("img", { name: "Ubuntu 24.04 LTS, connecting" });
  expect(mark.querySelector("svg")).toHaveAttribute("aria-hidden", "true");
  expect(mark.querySelector("svg > path")).toHaveAttribute("d", MARKS.ubuntu.path);
  expect(mark.querySelector("text")).toBeNull();
  const badge = () => tab.querySelector(".osg > .dot");
  expect(badge()).toHaveAttribute("data-state", "connecting");
  act(() => s().markUp(id, "b"));
  expect(badge()).toHaveAttribute("data-state", "up");
  expect(tab).toHaveAccessibleName("prod-db, Ubuntu 24.04 LTS, connected");
  act(() => s().applyEvent(id, { type: "Closed", data: { reason: "bye", hop: null } }));
  expect(badge()).toHaveAttribute("data-state", "closed");
  act(() => s().reconnect(id));
  act(() => s().fail(id, { kind: "Ssh", message: "nope" }));
  expect(badge()).toHaveAttribute("data-state", "failed");
});

it("tabs: a restored idle tab shows its host's cached glyph with the idle badge; the route card gets an OS line", () => {
  rememberOs("h1", { ...UBUNTU, id: "rocky", id_like: ["rhel"], pretty: "Rocky Linux 9.4" });
  s().restore([{ target: { hostId: "h1", quick: null }, title: "prod-db", pinned: true }]);
  tabs();
  const tab = screen.getByRole("tab", { name: "Pinned, prod-db, Rocky Linux 9.4, not connected (restored)" });
  expect(tab.querySelector(".osg svg > path")).toHaveAttribute("d", MARKS.rocky.path);
  expect(tab.querySelector(".osg > .dot")).toHaveAttribute("data-state", "idle");
  fireEvent.mouseEnter(tab);
  expect(screen.getByRole("group", { name: "Route" })).toHaveTextContent("Rocky Linux 9.4");
});

const table = (p: { connected?: string[]; connecting?: string[] } = {}) =>
  render(
    <HostTable
      hosts={[host("h1", "prod-db"), host("h2", "new-box")]}
      view="list"
      connected={new Set(p.connected)}
      connecting={new Set(p.connecting)}
      onOpen={noop}
      onEdit={noop}
      onDuplicate={noop}
      onDelete={noop}
      onAddTag={noop}
      onExport={noop}
    />,
  );

it("host rows: the glyph sits before the name, badged only while connected or connecting; unknown shows the dashed ?", () => {
  rememberOs("h1", UBUNTU);
  const { unmount } = table();
  const row = (name: RegExp) => screen.getByRole("row", { name });
  expect(
    within(row(/^prod-db/))
      .getByRole("img", { name: "Ubuntu 24.04 LTS" })
      .querySelector(".dot"),
  ).toBeNull();
  // The board's OS column: after Route, the OS name in dim text, or "Not detected yet".
  const heads = screen.getAllByRole("columnheader").map((h) => h.textContent);
  expect(heads.indexOf("OS")).toBe(heads.indexOf("Route") + 1);
  const osCell = (name: RegExp) => within(row(name)).getAllByRole("cell")[heads.indexOf("OS")];
  expect(osCell(/^prod-db/)).toHaveTextContent("Ubuntu 24.04 LTS");
  expect(osCell(/^prod-db/)).toHaveClass("dim");
  expect(osCell(/^new-box/)).toHaveTextContent("Not detected yet");
  const unknown = within(row(/^new-box/)).getByRole("img", { name: "OS not detected yet" });
  expect(unknown.querySelector("circle")).toHaveAttribute("stroke-dasharray", "3 2.6");
  unmount();
  table({ connected: ["h1"], connecting: ["h2"] });
  const up = within(row(/^prod-db/)).getByRole("img", { name: "Ubuntu 24.04 LTS, connected" });
  expect(up.querySelector(".dot")).toHaveAttribute("data-state", "up");
  const conn = within(row(/^new-box/)).getByRole("img", { name: "OS not detected yet, connecting" });
  expect(conn.querySelector(".dot")).toHaveAttribute("data-state", "connecting");
});

it("rail Host card: OS, Kernel and Detected rows, hidden until detected", () => {
  const { unmount } = render(<Rail tabId="hosts" hostId="h1" />);
  expect(screen.queryByText("Kernel")).toBeNull();
  expect(screen.queryByText("OS")).toBeNull();
  unmount();
  const at = Date.now();
  rememberOs("h1", UBUNTU, at);
  render(<Rail tabId="hosts" hostId="h1" />);
  const row = (k: string) => screen.getByText(k).closest(".kv");
  expect(row("OS")).toHaveTextContent("Ubuntu 24.04 LTS");
  expect(row("OS")?.querySelector(".osg svg")).toHaveAttribute("aria-hidden", "true");
  expect(row("Kernel")).toHaveTextContent("Linux 6.8 · x86_64");
  expect(row("Detected")).toHaveTextContent(`on connect, ${detectedWhen(at)}`);
});

it("detectedWhen: today, yesterday, else the date", () => {
  vi.useFakeTimers();
  vi.setSystemTime(new Date(2026, 10, 18, 12, 0));
  const t = (h: number, m: number, d = 18) => new Date(2026, 10, d, h, m).getTime();
  expect(detectedWhen(t(10, 2))).toBe("today 10:02");
  expect(detectedWhen(t(18, 40, 17))).toBe("yesterday 18:40");
  expect(detectedWhen(t(9, 0, 1))).toBe(new Date(t(9, 0, 1)).toLocaleDateString());
  vi.useRealTimers();
});

it("a remote desktop tab carries a desktop mark named by its protocol", () => {
  const remote = { serverId: "s", serverName: "Work desktops", dataSource: "d", connectionId: "1", protocol: "rdp" };
  const id = s().open({ remote }, "Office RDP");
  act(() => s().markUp(id, null));
  tabs();
  const tab = screen.getByRole("tab", { name: /Office RDP/ });
  expect(within(tab).getByRole("img", { name: "RDP, connected" })).toBeInTheDocument();
  expect(tab).toHaveAccessibleName("Office RDP, RDP, connected");
});
