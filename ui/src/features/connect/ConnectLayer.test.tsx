import { act, fireEvent, render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import type { ChainProgressDto, HostSummary } from "../../bindings";
import { useHosts } from "../../state/hosts";
import { useSessions } from "../../state/sessions";
import { onOpenEditor } from "../../state/ui";
import { ConnectLayer } from "./ConnectLayer";
import { logText, stamp } from "./ConnLogPanel";

const HOST: HostSummary = {
  id: "h-prod",
  label: "prod-db",
  hostname: "10.0.4.12",
  folder: [],
  port: 22,
  tags: [],
  chain_labels: ["bastion-eu", "db-jump"],
  chain_ids: [],
  vault_id: "v",
  totp: false,
  startup_snippet: null,
  username: null,
  identity: null,
  auth: null,
  terminal: null,
};

function Layer({ id }: { id: string }) {
  const s = useSessions((x) => x.sessions[id]);
  return s ? <ConnectLayer id={id} s={s} /> : null;
}
const prog = (id: string, hop_index: number, label: string, state: ChainProgressDto["state"]) =>
  act(() => useSessions.getState().applyEvent(id, { type: "Progress", data: { hop_index, label, state } }));
const nodeStates = (c: HTMLElement) => [...c.querySelectorAll(".co-node")].map((n) => n.getAttribute("data-state"));
const reduce = (on: boolean) =>
  vi.stubGlobal("matchMedia", (q: string) => ({
    matches: on && q.includes("reduced-motion"),
    addEventListener: () => {},
    removeEventListener: () => {},
  }));

beforeEach(() => {
  useSessions.setState({ sessions: {} });
  useHosts.setState({ hosts: [HOST] });
});
afterEach(() => {
  vi.unstubAllGlobals();
  vi.useRealTimers();
});

it("draws this device, each hop and the destination, driven by ChainProgress", () => {
  const id = useSessions.getState().open({ hostId: HOST.id }, "prod-db");
  const { container } = render(<Layer id={id} />);
  expect(screen.getByRole("heading", { name: "Connecting to prod-db" })).toBeInTheDocument();
  expect(screen.getByText("through bastion-eu → db-jump · 3 hops")).toBeInTheDocument();
  expect(nodeStates(container)).toEqual(["idle", "idle", "idle"]);
  expect(container.querySelectorAll(".co-link")).toHaveLength(3);

  prog(id, 0, "bastion-eu", { type: "Connecting" });
  // The link to the hop draws, with a pulse travelling along it.
  expect(container.querySelector(".co-link[data-state=connecting] animateMotion")).not.toBeNull();
  prog(id, 0, "bastion-eu", { type: "Up" });
  prog(id, 1, "db-jump", { type: "Authenticating" });
  expect(nodeStates(container)).toEqual(["up", "auth", "idle"]);
  // Up: the glow ring; authenticating: the orbiting ring.
  expect(container.querySelector(".co-node[data-state=up] .co-ring")).not.toBeNull();
  expect(container.querySelector(".co-node[data-state=auth] .co-orbit animateTransform")).not.toBeNull();
  prog(id, 1, "db-jump", { type: "Up" });
  prog(id, 2, "prod-db", { type: "Up" });
  expect(container.querySelector(".co-node[data-dest][data-state=up] .co-burst")).not.toBeNull();
  // The step list keeps the old hop list's text for screen readers.
  const steps = screen.getByRole("list", { name: "Connection progress" });
  expect(
    within(steps)
      .getAllByRole("listitem")
      .map((li) => li.textContent),
  ).toEqual(["✓ bastion-eu connected", "✓ db-jump connected", "✓ prod-db connected"]);
});

it("only finished links glow: nothing that moves carries an SVG filter", () => {
  const id = useSessions.getState().open({ hostId: HOST.id }, "prod-db");
  const { container } = render(<Layer id={id} />);
  prog(id, 0, "bastion-eu", { type: "Up" });
  prog(id, 1, "db-jump", { type: "Connecting" });
  const moving = container.querySelectorAll(".co-pulse, .co-link[data-state=connecting] .co-draw, .co-ring");
  expect(moving.length).toBeGreaterThan(0);
  moving.forEach((e) => expect(e).not.toHaveAttribute("filter"));
  expect(container.querySelector(".co-link[data-state=up] .co-glowline")).toHaveAttribute("filter");
  expect(container.querySelector(".co-link[data-state=connecting] .co-glowline")).toBeNull();
});

it("a direct connection is a single link", () => {
  const id = useSessions.getState().open({ quick: "admin@edge" }, "edge-switch");
  const { container } = render(<Layer id={id} />);
  prog(id, 0, "admin@edge", { type: "Connecting" });
  expect(container.querySelectorAll(".co-link")).toHaveLength(1);
  expect(nodeStates(container)).toEqual(["connecting"]);
  expect(screen.getByText("direct")).toBeInTheDocument();
});

it("a failed hop shows the diamond, the board's title and subtitle, Retry and Edit route", async () => {
  const id = useSessions.getState().open({ hostId: HOST.id }, "prod-db");
  const { container } = render(<Layer id={id} />);
  prog(id, 0, "bastion-eu", { type: "Up" });
  prog(id, 1, "db-jump", { type: "Failed", data: "connection refused" });
  act(() => useSessions.getState().fail(id, { kind: "Ssh", message: "connection refused" }));
  expect(nodeStates(container)).toEqual(["up", "failed", "idle"]);
  expect(container.querySelector(".co-node[data-state=failed] .co-shake .co-diamond")).not.toBeNull();
  expect(screen.getByText("prod-db · not reached")).toBeInTheDocument();
  expect(screen.getByRole("heading", { name: "Couldn’t reach prod-db" })).toBeInTheDocument();
  expect(screen.getByText("db-jump: connection refused · Retry or edit the route")).toBeInTheDocument();
  expect(screen.getByRole("button", { name: "Edit route" })).toBeInTheDocument();
  await userEvent.click(screen.getByRole("button", { name: "Retry" }));
  expect(useSessions.getState().sessions[id]?.state).toBe("connecting");
  expect(nodeStates(container)).toEqual(["idle", "idle", "idle"]);
});

it("reduced motion renders the static view: states without pulse, orbit, ring, burst or shake", () => {
  reduce(true);
  const id = useSessions.getState().open({ hostId: HOST.id }, "prod-db");
  const { container } = render(<Layer id={id} />);
  prog(id, 0, "bastion-eu", { type: "Connecting" });
  prog(id, 0, "bastion-eu", { type: "Up" });
  prog(id, 1, "db-jump", { type: "Authenticating" });
  expect(container.querySelector(".co-route")).toHaveAttribute("data-reduced", "true");
  expect(nodeStates(container)).toEqual(["up", "auth", "idle"]);
  expect(container.querySelector("animateMotion, animateTransform, .co-ring, .co-burst")).toBeNull();
  expect(screen.getByText("db-jump · authenticating")).toBeInTheDocument();
  expect(screen.getByText("hop 2 of 3 · authenticating")).toBeInTheDocument();
  // Up hides the overlay at once: no burst-and-fade exit.
  prog(id, 2, "prod-db", { type: "Up" });
  act(() => useSessions.getState().markUp(id, "b"));
  expect(container.querySelector(".co")).toBeNull();
});

it("the destination's cached OS glyph shows on its node", () => {
  localStorage.clear();
  const id = useSessions.getState().open({ hostId: HOST.id }, "prod-db");
  act(() =>
    useSessions.getState().applyEvent(id, {
      type: "OsDetected",
      data: { id: "ubuntu", id_like: ["debian"], pretty: "Ubuntu 24.04", kernel: null, arch: null },
    }),
  );
  const { container } = render(<Layer id={id} />);
  expect(container.querySelector(".co-node[data-dest] .co-glyph svg")).not.toBeNull();
});

it("after the destination is up, the overlay stays for its burst and fade, then leaves", () => {
  vi.useFakeTimers();
  const id = useSessions.getState().open({ hostId: HOST.id }, "prod-db");
  const { container } = render(<Layer id={id} />);
  act(() => useSessions.getState().markUp(id, "b"));
  expect(container.querySelector(".co")).toHaveAttribute("data-leaving", "true");
  act(() => vi.advanceTimersByTime(800));
  expect(container.querySelector(".co")).toBeNull();
});

it("the polite live region announces each hop's state, then Connected", () => {
  vi.useFakeTimers();
  const id = useSessions.getState().open({ hostId: HOST.id }, "prod-db");
  render(<Layer id={id} />);
  const live = screen.getAllByRole("status").find((e) => e.getAttribute("aria-live") === "polite");
  expect(live).toHaveClass("sr");
  expect(live).toHaveTextContent("");
  prog(id, 0, "bastion-eu", { type: "Up" });
  prog(id, 1, "db-jump", { type: "Authenticating" });
  expect(live).toHaveTextContent("db-jump: authenticating");
  prog(id, 1, "db-jump", { type: "Up" });
  prog(id, 2, "prod-db", { type: "Up" });
  expect(live).toHaveTextContent("Connected");
  // The overlay goes once the shell is up; the region (and its last word) stays.
  act(() => useSessions.getState().markUp(id, "b"));
  act(() => vi.advanceTimersByTime(800));
  expect(document.querySelector(".co")).toBeNull();
  expect(live).toBeInTheDocument();
  expect(live).toHaveTextContent("Connected");
});

it("Edit route opens the host editor on this host", async () => {
  const opened = vi.fn();
  const off = onOpenEditor(opened);
  const id = useSessions.getState().open({ hostId: HOST.id }, "prod-db");
  render(<Layer id={id} />);
  prog(id, 0, "bastion-eu", { type: "Failed", data: "timed out" });
  act(() => useSessions.getState().fail(id, { kind: "Timeout", message: "timed out" }));
  await userEvent.click(screen.getByRole("button", { name: "Edit route" }));
  expect(opened).toHaveBeenCalledWith("host", HOST.id);
  off();
});

it("a host whose vault hasn't added this device says so plainly, naming the admins", () => {
  const id = useSessions.getState().open({ hostId: HOST.id }, "prod-db");
  render(<Layer id={id} />);
  const message =
    "This device isn't in Platform team yet. Add it from Settings › Devices on another of your computers, or ask Priya and Marco.";
  act(() => useSessions.getState().fail(id, { kind: "NotInVault", message }));
  expect(screen.getByText(message)).toBeInTheDocument();
  expect(screen.queryByText(/crypto error|No matching keys/)).toBeNull();
});

it("a quick connect has no Edit route and takes its hop's name from the backend", () => {
  const id = useSessions.getState().open({ quick: "edge" }, "edge");
  const { container } = render(<Layer id={id} />);
  prog(id, 0, "me@edge", { type: "Failed", data: "refused" });
  act(() => useSessions.getState().fail(id, { kind: "Io", message: "refused" }));
  expect(nodeStates(container)).toEqual(["failed"]);
  expect(screen.queryByRole("button", { name: "Edit route" })).toBeNull();
});

it("Show log opens the panel; Copy copies plain text; Close and Esc close it; reconnect starts a new list", async () => {
  const writeText = vi.fn(async () => {});
  vi.stubGlobal("navigator", { ...navigator, clipboard: { writeText } });
  const id = useSessions.getState().open({ hostId: HOST.id }, "prod-db");
  render(<Layer id={id} />);
  const line = (text: string, at_ms: number, level: "Info" | "Error" = "Info") =>
    act(() => useSessions.getState().applyEvent(id, { type: "Log", data: { at_ms, hop: 0, level, text } }));
  line("tcp 203.0.113.7:22 connected", 19);
  line("bastion-eu: failed (Io): io error: refused", 40, "Error");

  await userEvent.click(screen.getByRole("button", { name: "Show log" }));
  const panel = screen.getByRole("region", { name: "Connection log" });
  const log = within(panel).getByRole("log");
  expect(log).toHaveFocus();
  expect(screen.getByRole("button", { name: "Hide log" })).toHaveAttribute("aria-expanded", "true");
  expect(within(panel).getByText("prod-db · this attempt")).toBeInTheDocument();
  expect(within(panel).getByText(/Secrets are never logged/)).toBeInTheDocument();
  const lines = log.querySelectorAll(".clog-line");
  expect([...lines].map((l) => l.getAttribute("data-level"))).toEqual(["Info", "Error"]);

  const start = useSessions.getState().sessions[id]?.logStart ?? 0;
  await userEvent.click(within(panel).getByRole("button", { name: "Copy log" }));
  expect(writeText).toHaveBeenCalledWith(
    `${stamp(start + 19)}  tcp 203.0.113.7:22 connected\n${stamp(start + 40)}  bastion-eu: failed (Io): io error: refused`,
  );

  await userEvent.click(within(panel).getByRole("button", { name: "Close log" }));
  expect(screen.queryByRole("region", { name: "Connection log" })).toBeNull();
  await userEvent.click(screen.getByRole("button", { name: "Show log" }));
  fireEvent.keyDown(screen.getByRole("log"), { key: "Escape" });
  expect(screen.queryByRole("region", { name: "Connection log" })).toBeNull();

  await userEvent.click(screen.getByRole("button", { name: "Show log" }));
  act(() => useSessions.getState().reconnect(id));
  expect(screen.getByRole("log")).toHaveTextContent("No steps yet.");
  line("tcp 203.0.113.7:22 connected", 5);
  expect(screen.getByRole("log").querySelectorAll(".clog-line")).toHaveLength(1);
});

it("the closed panel has the same log toggle", async () => {
  const id = useSessions.getState().open({ hostId: HOST.id }, "prod-db");
  render(<Layer id={id} />);
  act(() => useSessions.getState().applyEvent(id, { type: "Closed", data: { reason: "connection lost", hop: null } }));
  expect(screen.getByText("connection lost")).toBeInTheDocument();
  // The toggle is a control, not part of the announced status.
  const status = screen.getByText("connection lost").closest("[role=status]");
  expect(status).not.toBeNull();
  expect(within(status as HTMLElement).queryByRole("button", { name: "Show log" })).toBeNull();
  await userEvent.click(screen.getByRole("button", { name: "Show log" }));
  expect(screen.getByRole("region", { name: "Connection log" })).toBeInTheDocument();
});

it("closing the log returns focus to the toggle that opened it", async () => {
  const id = useSessions.getState().open({ hostId: HOST.id }, "prod-db");
  render(<Layer id={id} />);
  await userEvent.click(screen.getByRole("button", { name: "Show log" }));
  await userEvent.click(screen.getByRole("button", { name: "Close log" }));
  expect(screen.getByRole("button", { name: "Show log" })).toHaveFocus();
  await userEvent.click(screen.getByRole("button", { name: "Show log" }));
  fireEvent.keyDown(screen.getByRole("log"), { key: "Escape" });
  expect(screen.getByRole("button", { name: "Show log" })).toHaveFocus();
});

it("closing the log over a live shell returns focus to the terminal", async () => {
  const id = useSessions.getState().open({ hostId: HOST.id }, "prod-db");
  act(() => {
    useSessions.getState().markUp(id, "b");
    useSessions.getState().setLogOpen(id, true);
  });
  vi.useFakeTimers({ shouldAdvanceTime: true });
  render(
    <div className="tv-body">
      <textarea className="xterm-helper-textarea" aria-label="Terminal input" />
      <Layer id={id} />
    </div>,
  );
  act(() => vi.advanceTimersByTime(1000));
  fireEvent.keyDown(screen.getByRole("log"), { key: "Escape" });
  expect(screen.getByLabelText("Terminal input")).toHaveFocus();
});

it("Copy says when the clipboard refuses", async () => {
  vi.stubGlobal("navigator", {
    ...navigator,
    clipboard: { writeText: vi.fn(async () => Promise.reject(new Error("denied"))) },
  });
  const id = useSessions.getState().open({ hostId: HOST.id }, "prod-db");
  act(() => useSessions.getState().setLogOpen(id, true));
  render(<Layer id={id} />);
  await userEvent.click(screen.getByRole("button", { name: "Copy log" }));
  expect(await screen.findByText("Copy failed.")).toBeInTheDocument();
});

it("stamps are local wall-clock time with milliseconds, and the copied text has one line per step", () => {
  const t = new Date(2026, 10, 18, 10, 2, 4, 112).getTime();
  expect(stamp(t)).toBe("10:02:04.112");
  expect(logText([{ at_ms: 0, hop: null, level: "Info", text: "a" }], t)).toBe("10:02:04.112  a");
});
