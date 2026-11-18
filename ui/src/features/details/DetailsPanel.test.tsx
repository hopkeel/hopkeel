import { fireEvent, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import type { HostSummary } from "../../bindings";
import { useHosts } from "../../state/hosts";
import { useSessions } from "../../state/sessions";
import { useUi } from "../../state/ui";
import { DetailsPanel } from "./DetailsPanel";
import { listSections, registerSection, unregisterSection } from "./sections";

const base: HostSummary = { id: "h1", label: "db", folder: ["prod"], hostname: "10.0.0.1", port: 22, tags: ["web"], chain_labels: [], username: null, identity: null, auth: null };
const set = (h: Partial<HostSummary>) => useHosts.setState({ hosts: [{ ...base, ...h }] });

afterEach(() => ["t-a", "t-b", "t-null"].forEach(unregisterSection));
beforeEach(() => {
  useUi.setState({ detailsOpen: true });
  useSessions.setState({ sessions: {} });
  vi.stubGlobal("localStorage", { getItem: vi.fn(), setItem: vi.fn() });
});

it("registry orders by order and hides sections that render null", () => {
  registerSection({ id: "t-b", title: "B", order: 2000, render: () => "b" });
  registerSection({ id: "t-a", title: "A", order: 1999, render: () => "a" });
  registerSection({ id: "t-null", title: "Hidden", order: 2001, render: () => null });
  const ids = listSections().map((s) => s.id);
  expect(ids.indexOf("t-a")).toBeLessThan(ids.indexOf("t-b"));
  set({});
  render(<DetailsPanel hostId="h1" />);
  expect(screen.getByRole("heading", { name: "B" })).toBeInTheDocument();
  expect(screen.queryByRole("heading", { name: "Hidden" })).toBeNull();
});

it("shows username-only and identity variants", () => {
  set({ username: "root" });
  const { unmount } = render(<DetailsPanel hostId="h1" />);
  expect(screen.getByText("root")).toBeInTheDocument();
  expect(screen.getByText("username only")).toBeInTheDocument();
  expect(screen.getByText("10.0.0.1:22")).toBeInTheDocument();
  expect(screen.getByText("Direct")).toBeInTheDocument();
  unmount();
  set({ username: "dev", identity: "Dev", auth: "agent", chain_labels: ["bastion"] });
  render(<DetailsPanel hostId="h1" />);
  expect(screen.getByText("Dev · SSH agent")).toBeInTheDocument();
  expect(screen.getByText("bastion → db")).toBeInTheDocument();
});

it("route shows live hop states from the session", () => {
  set({ chain_labels: ["bastion"] });
  const id = useSessions.getState().open({ hostId: "h1" }, "db");
  useSessions.getState().applyEvent(id, { type: "Progress", data: { hop_index: 0, label: "bastion", state: { type: "Up" } } });
  useSessions.getState().applyEvent(id, { type: "Progress", data: { hop_index: 1, label: "db", state: { type: "Failed", data: "refused" } } });
  render(<DetailsPanel hostId="h1" session={useSessions.getState().sessions[id]} />);
  expect(screen.getByText("Connected")).toBeInTheDocument();
  expect(screen.getByText("refused")).toBeInTheDocument();
  expect(screen.getByRole("heading", { name: "Session" })).toBeInTheDocument();
});

it("toggle hides, shows and persists", () => {
  set({});
  render(<DetailsPanel hostId="h1" />);
  fireEvent.click(screen.getByRole("button", { name: "Hide details" }));
  expect(localStorage.setItem).toHaveBeenLastCalledWith("hopline.details.open", "0");
  expect(screen.queryByRole("heading", { name: "Host" })).toBeNull();
  fireEvent.click(screen.getByRole("button", { name: "Show details" }));
  expect(localStorage.setItem).toHaveBeenLastCalledWith("hopline.details.open", "1");
  expect(screen.getByRole("heading", { name: "Host" })).toBeInTheDocument();
});

it("hints when no host is selected", () => {
  render(<DetailsPanel hostId={null} />);
  expect(screen.getByText("Select a host to see its details")).toBeInTheDocument();
});
