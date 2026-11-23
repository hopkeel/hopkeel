import { act, fireEvent, render, screen, within } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import type { ChainProgressDto, HostSummary } from "../../bindings";
import { useHosts } from "../../state/hosts";
import { cancelReconnect } from "../../state/reconnect";
import { useSessions, type Session } from "../../state/sessions";
import { setSetting } from "../../state/tabs";
import { useUi } from "../../state/ui";
import { ConnectLayer } from "./ConnectLayer";
import { usePanes } from "../panes/panes";

// Task R (owner, 2026-11-19): connection lost, reconnecting and gave up reuse the connecting route.
const HOST = {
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
  unverified_change: null,
  unverified_waiting: 0,
  holds_secrets: false,
  username: null,
  identity: null,
  auth: null,
  terminal: null,
} satisfies HostSummary;

function Layer({ id }: { id: string }) {
  const s = useSessions((x) => x.sessions[id]);
  return s ? <ConnectLayer id={id} s={s} /> : null;
}
const st = () => useSessions.getState();
const prog = (id: string, hop_index: number, label: string, state: ChainProgressDto["state"]) =>
  act(() => st().applyEvent(id, { type: "Progress", data: { hop_index, label, state } }));
const nodeStates = (c: HTMLElement) => [...c.querySelectorAll(".co-node")].map((n) => n.getAttribute("data-state"));
const labels = (c: HTMLElement) => [...c.querySelectorAll(".co-node > .co-label")].map((n) => n.textContent);
const status = () => document.querySelector('.sr[role="status"]')?.textContent;
const reduce = (on: boolean) =>
  vi.stubGlobal("matchMedia", (q: string) => ({
    matches: on && q.includes("reduced-motion"),
    addEventListener: () => {},
    removeEventListener: () => {},
  }));

/** Up through all three hops, then db-jump (hop 1) drops. */
function dropAtDbJump() {
  const id = st().open({ hostId: HOST.id }, "prod-db");
  const r = render(<Layer id={id} />);
  ["bastion-eu", "db-jump", "prod-db"].forEach((l, i) => prog(id, i, l, { type: "Up" }));
  act(() => st().markUp(id, "b1"));
  act(() => st().applyEvent(id, { type: "Closed", data: { reason: "hop db-jump disconnected", hop: 1 } }));
  return { id, ...r };
}

beforeEach(() => {
  vi.useFakeTimers();
  useSessions.setState({ sessions: {} });
  useHosts.setState({ hosts: [HOST] });
  setSetting({ autoReconnect: true });
});
afterEach(() => {
  for (const id of Object.keys(st().sessions)) cancelReconnect(id);
  vi.clearAllTimers();
  vi.useRealTimers();
  vi.unstubAllGlobals();
});

it("connection lost: the dropped hop on the route, Try N of 6, the countdown with Cancel, one Reconnect", () => {
  const { container } = dropAtDbJump();
  expect(screen.getByRole("heading", { name: "Connection to db-jump lost" })).toBeInTheDocument();
  expect(screen.getByText("db-jump: connection lost · Try 1 of 6")).toBeInTheDocument();
  expect(nodeStates(container)).toEqual(["up", "failed", "idle"]);
  // A dropped session's destination was reached once: it reads "connection lost", not "not reached".
  expect(labels(container)).toEqual(["bastion-eu", "db-jump", "prod-db · connection lost"]);
  expect(container.querySelector(".co")?.getAttribute("data-mode")).toBe("lost");
  expect(screen.getByText("✗ db-jump connection lost")).toBeInTheDocument();
  expect(screen.getByText(/Reconnecting in 2 s/)).toBeInTheDocument();
  expect(screen.getByRole("button", { name: "Cancel reconnect" })).toBeInTheDocument();
  expect(screen.getAllByRole("button", { name: /^(Retry|Reconnect)$/ })).toHaveLength(1);
  // A-05: the always-mounted status region carries the state; the ticking seconds stay out of it.
  expect(status()).toBe("Connection to db-jump lost. db-jump: connection lost · Try 1 of 6");
  expect(screen.getByText(/Reconnecting in/).closest('[role="status"]')).toBeNull();
});

it("a drop with no hop to blame marks the destination with the close reason", () => {
  const id = st().open({ hostId: HOST.id }, "prod-db");
  const { container } = render(<Layer id={id} />);
  act(() => st().markUp(id, "b1"));
  act(() => st().applyEvent(id, { type: "Closed", data: { reason: "output buffer overflow", hop: null } }));
  expect(screen.getByRole("heading", { name: "Connection to prod-db lost" })).toBeInTheDocument();
  expect(screen.getByText("prod-db: output buffer overflow · Try 1 of 6")).toBeInTheDocument();
  expect(nodeStates(container)).toEqual(["up", "up", "failed"]);
});

it("a try that fails with no failed hop shows its error, and gave up names it as the last error", () => {
  const { id } = dropAtDbJump();
  act(() => vi.advanceTimersByTime(2000));
  act(() => st().fail(id, { kind: "Timeout", message: "timed out after 15 s" }));
  expect(screen.getByText("db-jump: timed out after 15 s · Try 2 of 6")).toBeInTheDocument();
  act(() => st().setRetry(id, { n: 6, at: 0 }));
  expect(screen.getByText("Last error · db-jump: timed out after 15 s")).toBeInTheDocument();
});

it("reconnecting: the route re-dials hop by hop and keeps Try N of 6 during the dial, with Cancel", () => {
  const { id, container } = dropAtDbJump();
  act(() => vi.advanceTimersByTime(2000));
  expect(st().sessions[id]?.state).toBe("connecting");
  expect(screen.getByRole("heading", { name: "Reconnecting to prod-db" })).toBeInTheDocument();
  expect(screen.getByText("through bastion-eu → db-jump · 3 hops · Try 1 of 6")).toBeInTheDocument();
  expect(container.querySelector(".co")?.getAttribute("data-mode")).toBe("reconnecting");
  // A-05: the state and the try number are announced before any hop has started.
  expect(status()).toBe("Reconnecting to prod-db. through bastion-eu → db-jump · 3 hops · Try 1 of 6");
  prog(id, 0, "bastion-eu", { type: "Up" });
  prog(id, 1, "db-jump", { type: "Authenticating" });
  expect(nodeStates(container)).toEqual(["up", "auth", "idle"]);
  expect(status()).toBe(
    "Reconnecting to prod-db. through bastion-eu → db-jump · 3 hops · Try 1 of 6. db-jump: authenticating",
  );
  expect(container.querySelector(".co-node[data-state=auth] .co-orbit")).not.toBeNull();
  expect(screen.getByText("through bastion-eu → db-jump · 3 hops · Try 1 of 6")).toBeInTheDocument();
  expect(screen.getAllByRole("button", { name: "Cancel reconnect" })).toHaveLength(1);
  expect(screen.queryByRole("button", { name: /^(Retry|Reconnect)$/ })).toBeNull();
});

it("Cancel aborts the in-flight try and leaves the lost state with Reconnect and no further tries", () => {
  const { id } = dropAtDbJump();
  act(() => vi.advanceTimersByTime(2000));
  const attempt = st().sessions[id]?.attempt ?? 0;
  fireEvent.click(screen.getByRole("button", { name: "Cancel reconnect" }));
  expect(st().sessions[id]).toMatchObject({ state: "closed", retry: null, attempt: attempt + 1 });
  expect(screen.getByRole("heading", { name: "Connection to db-jump lost" })).toBeInTheDocument();
  expect(screen.getByText("db-jump: connection lost")).toBeInTheDocument();
  expect(screen.queryByText(/Reconnecting in/)).toBeNull();
  expect(screen.queryByRole("button", { name: "Cancel reconnect" })).toBeNull();
  expect(screen.getAllByRole("button", { name: "Reconnect" })).toHaveLength(1);
  act(() => vi.advanceTimersByTime(120_000));
  expect(st().sessions[id]?.attempt).toBe(attempt + 1);
});

const gaveUp = (pinned: boolean) =>
  ({
    tab: "t",
    title: "prod-db",
    hostId: HOST.id,
    target: { hostId: HOST.id, quick: null },
    state: "closed",
    progress: [
      { hop_index: 0, label: "bastion-eu", state: { type: "Up" } },
      { hop_index: 1, label: "db-jump", state: { type: "Failed", data: "connection refused (10.0.1.4:22)" } },
    ],
    reason: null,
    error: { kind: "Io", message: "connection refused" },
    attempt: 6,
    warnings: [],
    pinned,
    log: [],
    logStart: 0,
    logOpen: false,
    os: null,
    lost: { hop: 1 },
    retry: { n: 6, at: 0 },
  }) as unknown as Session;

it("gave up: the last error under the failing hop, and Reconnect, Show log and Close tab", () => {
  const closeTab = vi.fn();
  useUi.setState({ closeTab });
  useSessions.setState({ sessions: { t: gaveUp(false) } });
  const { container } = render(<Layer id="t" />);
  expect(screen.getByRole("heading", { name: "Gave up after 6 tries" })).toBeInTheDocument();
  expect(screen.getByText("Last error · db-jump: connection refused (10.0.1.4:22)")).toBeInTheDocument();
  const failed = container.querySelector(".co-node[data-state=failed]") as HTMLElement;
  expect(within(failed).getByText("connection refused (10.0.1.4:22)")).toHaveClass("co-note");
  expect(container.querySelector(".co")?.getAttribute("data-mode")).toBe("gaveup");
  const actions = container.querySelector(".co-actions") as HTMLElement;
  expect(
    within(actions)
      .getAllByRole("button")
      .map((b) => b.textContent),
  ).toEqual(["Reconnect", "Show log", "Close tab"]);
  // Show log moves into the actions: there is one toggle, not two.
  expect(screen.getAllByRole("button", { name: "Show log" })).toHaveLength(1);
  fireEvent.click(screen.getByRole("button", { name: "Close tab" }));
  expect(closeTab).toHaveBeenCalledWith("t");
  fireEvent.click(screen.getByRole("button", { name: "Show log" }));
  expect(st().sessions.t?.logOpen).toBe(true);
  fireEvent.click(screen.getByRole("button", { name: "Reconnect" }));
  expect(st().sessions.t).toMatchObject({ state: "connecting", attempt: 7, retry: null });
});

// Second pass A-I1 (P75): in a split tab, the gave-up pane offers Close pane, which leaves its sibling's shell alive.
it("gave up in a split tab: Close pane closes only this pane, the sibling stays", () => {
  const closeTab = vi.fn();
  useUi.setState({ closeTab });
  const sibling = { ...gaveUp(false), state: "up", progress: [], error: null, lost: null, retry: null };
  useSessions.setState({ sessions: { t: gaveUp(false), b: sibling as Session } });
  usePanes.setState({
    trees: {
      t: {
        kind: "split",
        dir: "row",
        ratio: 0.5,
        a: { kind: "leaf", sessionId: "t" },
        b: { kind: "leaf", sessionId: "b" },
      },
    },
    focused: { t: "b" },
  });
  render(<Layer id="t" />);
  expect(screen.queryByRole("button", { name: "Close tab" })).toBeNull();
  fireEvent.click(screen.getByRole("button", { name: "Close pane" }));
  expect(closeTab).not.toHaveBeenCalled();
  expect(st().sessions.t).toBeUndefined();
  expect(st().sessions.b?.state).toBe("up");
  expect(usePanes.getState().trees.t).toEqual({ kind: "leaf", sessionId: "b" });
});

it("gave up on a pinned tab has no Close tab", () => {
  useSessions.setState({ sessions: { t: gaveUp(true) } });
  render(<Layer id="t" />);
  expect(screen.queryByRole("button", { name: "Close tab" })).toBeNull();
});

it("a first connect that fails keeps its Retry and Edit route card", () => {
  const id = st().open({ hostId: HOST.id }, "prod-db");
  const { container } = render(<Layer id={id} />);
  prog(id, 0, "bastion-eu", { type: "Failed", data: "refused" });
  act(() => st().fail(id, { kind: "Io", message: "refused" }));
  expect(screen.getByRole("heading", { name: "Couldn’t reach prod-db" })).toBeInTheDocument();
  expect(screen.getByRole("button", { name: "Retry" })).toBeInTheDocument();
  expect(screen.getByRole("button", { name: "Edit route" })).toBeInTheDocument();
  expect(container.querySelector(".co")?.hasAttribute("data-mode")).toBe(false);
});

it("reduced motion: reconnecting draws lit, active and pending hops without the orbit or pulse", () => {
  reduce(true);
  const { id, container } = dropAtDbJump();
  act(() => vi.advanceTimersByTime(2000));
  prog(id, 0, "bastion-eu", { type: "Up" });
  prog(id, 1, "db-jump", { type: "Authenticating" });
  expect(nodeStates(container)).toEqual(["up", "auth", "idle"]);
  expect(container.querySelector("animateTransform, animateMotion, .co-orbit, .co-ring")).toBeNull();
  expect(screen.getByText("hop 2 of 3 · authenticating · Try 1 of 6")).toBeInTheDocument();
});

it("the lost hop is found by its index, not its name (two hops with the same name)", () => {
  useHosts.setState({ hosts: [{ ...HOST, chain_labels: ["jump", "jump"] }] });
  const id = st().open({ hostId: HOST.id }, "prod-db");
  const { container } = render(<Layer id={id} />);
  ["jump", "jump", "prod-db"].forEach((l, i) => prog(id, i, l, { type: "Up" }));
  act(() => st().markUp(id, "b1"));
  act(() => st().applyEvent(id, { type: "Closed", data: { reason: "hop jump disconnected", hop: 1 } }));
  expect(nodeStates(container)).toEqual(["up", "failed", "idle"]);
});

it("remote error text in the step list is made safe to show", () => {
  useSessions.setState({
    sessions: {
      t: {
        ...gaveUp(false),
        progress: [{ hop_index: 0, label: "b", state: { type: "Failed", data: "refused\u001b[31m\u202e" } }],
      } as unknown as Session,
    },
  });
  render(<Layer id="t" />);
  const steps = screen.getByRole("list", { name: "Connection progress" });
  expect(steps.textContent).not.toContain("\u001b");
  expect(steps.textContent).not.toContain("\u202e");
  expect(steps.textContent).toContain("\\u202e");
});

it("a dropped route replays no glow rings on the hops that were up", () => {
  const { container } = dropAtDbJump();
  expect(container.querySelector(".co-route")?.hasAttribute("data-dropped")).toBe(true);
  expect(container.querySelector(".co-ring")).toBeNull();
});

it("a retry that comes up keeps the reconnecting look and title through the fade", () => {
  const { id, container } = dropAtDbJump();
  act(() => vi.advanceTimersByTime(2000));
  act(() => st().markUp(id, "b2"));
  expect(st().sessions[id]?.retry).toBeNull();
  expect(container.querySelector(".co")?.hasAttribute("data-leaving")).toBe(true);
  expect(container.querySelector(".co")?.getAttribute("data-mode")).toBe("reconnecting");
  expect(screen.getByRole("heading", { name: "Reconnecting to prod-db" })).toBeInTheDocument();
  // Nothing left to cancel: the try is up.
  expect(screen.queryByRole("button", { name: "Cancel reconnect" })).toBeNull();
  act(() => vi.advanceTimersByTime(800));
  expect(container.querySelector(".co")).toBeNull();
});
