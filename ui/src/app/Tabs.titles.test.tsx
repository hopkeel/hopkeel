import { act, render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, expect, it } from "vitest";
import type { HostSummary } from "../bindings";
import { useHosts } from "../state/hosts";
import { useSessions } from "../state/sessions";
import { setSetting, useSettings } from "../state/tabs";
import { RouteCard } from "./RouteCard";
import { Tabs } from "./Tabs";

const HOST: HostSummary = {
  id: "p",
  label: "prod-db",
  folder: [],
  hostname: "10.0.0.7",
  port: 22,
  tags: [],
  chain_labels: [],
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
};
const nop = () => {};

beforeEach(() => {
  localStorage.clear();
  useSessions.setState({ sessions: {} });
  useHosts.setState({ hosts: [HOST] });
  useSettings.setState({ programTitles: true });
});

const openUp = (title?: string) => {
  const id = useSessions.getState().open({ hostId: "p" }, "prod-db");
  useSessions.getState().markUp(id, "b");
  if (title) useSessions.getState().setOscTitle(id, title);
  return id;
};
const strip = (active = "hosts") => render(<Tabs active={active} onSelect={nop} onClose={nop} />);

it("shows host · program, the program in its own dim span, and names the tab host, program, state", () => {
  const id = openUp("vim app.toml");
  strip(id);
  const tab = screen.getByRole("tab", { name: "prod-db, vim app.toml, connected" });
  expect(tab.querySelector(".tab-name")).toHaveTextContent(/^prod-db$/);
  expect(tab.querySelector(".tab-prog")).toHaveTextContent("· vim app.toml");
  // The close button keeps the host name only.
  expect(screen.getByRole("button", { name: "Close prod-db" })).toBeInTheDocument();
  // No live region: title changes are not announced.
  expect(tab.closest("[aria-live]")).toBeNull();
  expect(tab.querySelector("[aria-live]")).toBeNull();
});

it("puts the program before the OS when the OS is known", () => {
  const id = openUp("htop");
  useSessions.getState().applyEvent(id, {
    type: "OsDetected",
    data: { id: "ubuntu", id_like: ["debian"], pretty: "Ubuntu 24.04 LTS", kernel: null, arch: null },
  });
  strip(id);
  expect(screen.getByRole("tab", { name: "prod-db, htop, Ubuntu 24.04 LTS, connected" })).toBeInTheDocument();
});

it("keeps the accessible name unchanged without a title, and follows the title as it changes and clears", () => {
  const id = openUp();
  strip(id);
  expect(screen.getByRole("tab", { name: "Connected prod-db" })).toBeInTheDocument();
  act(() => useSessions.getState().setOscTitle(id, "less log.txt"));
  expect(screen.getByRole("tab", { name: "prod-db, less log.txt, connected" })).toBeInTheDocument();
  act(() => useSessions.getState().applyEvent(id, { type: "Closed", data: null }));
  const tab = screen.getByRole("tab", { name: "Closed prod-db" });
  expect(tab.querySelector(".tab-prog")).toBeNull();
});

it("shows the local foreground fallback, and an OSC title wins over it", () => {
  const id = useSessions.getState().open({ local: true });
  useSessions.getState().markUp(id, "b");
  useSessions.getState().applyEvent(id, { type: "Foreground", data: { name: "sleep" } });
  strip(id);
  const tab = screen.getByRole("tab", { name: /This device, sleep, / });
  expect(tab.querySelector(".tab-prog")).toHaveTextContent("· sleep");
  act(() => useSessions.getState().setOscTitle(id, "top - 10:02"));
  expect(tab.querySelector(".tab-prog")).toHaveTextContent("· top - 10:02");
});

it("with the setting off, the tab, its name and the route card show no title", () => {
  const id = openUp("vim app.toml");
  setSetting({ programTitles: false });
  strip(id);
  const tab = screen.getByRole("tab", { name: "Connected prod-db" });
  expect(tab.querySelector(".tab-prog")).toBeNull();
  render(<RouteCard id="rc" tabId={id} top={0} left={0} />);
  expect(screen.queryByText(/Running:/)).toBeNull();
});

it("a pinned tab keeps its host label; the title is in its name and on hover only", async () => {
  const id = openUp("vim app.toml");
  useSessions.getState().setPinned(id, true);
  strip();
  const tab = screen.getByRole("tab", { name: "Pinned, prod-db, vim app.toml, connected" });
  expect(tab.querySelector(".tab-prog")).toBeNull();
  await userEvent.hover(tab);
  expect(within(screen.getByRole("group", { name: "Route" })).getByText("Running: vim app.toml")).toBeInTheDocument();
});

it("the route card shows the full title on its own line, as text", () => {
  const long = `vim ${"a".repeat(100)} <b>x</b>`;
  const id = openUp(long);
  render(<RouteCard id="rc" tabId={id} top={0} left={0} />);
  const line = screen.getByText(/^Running: /);
  expect(line).toHaveTextContent(`Running: ${long}`);
  expect(line.querySelector("b")).toBeNull();
});

it("an unverified change waiting on the tab's host: the tab's name says so and the route card has the line", () => {
  useHosts.setState({ hosts: [{ ...HOST, unverified_change: "A newer version…", unverified_waiting: 1 }] });
  const id = openUp();
  strip(id);
  expect(screen.getByRole("tab", { name: "Connected prod-db, unverified change waiting" })).toBeInTheDocument();
  render(<RouteCard id="rc" tabId={id} top={0} left={0} />);
  expect(screen.getByText("Using the trusted version · 1 unverified change waiting")).toBeInTheDocument();
  act(() => useHosts.setState({ hosts: [{ ...HOST, unverified_change: "…", unverified_waiting: 2 }] }));
  expect(screen.getByText("Using the trusted version · 2 unverified changes waiting")).toBeInTheDocument();
  act(() => useHosts.setState({ hosts: [HOST] }));
  expect(screen.queryByText(/Using the trusted version/)).toBeNull();
  expect(screen.getByRole("tab", { name: "Connected prod-db" })).toBeInTheDocument();
});
