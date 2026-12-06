import { fireEvent, render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, expect, it, onTestFinished, vi } from "vitest";
import type { GuacConnection, GuacServer } from "../../bindings";
import { useHosts } from "../../state/hosts";
import { useSessions } from "../../state/sessions";
import { useUi } from "../../state/ui";
import { useRailPrefs } from "../rail/prefs";
import { Rail } from "../rail/Rail";
import { registerRailCard, unregisterRailCard } from "../rail/cards";
// oxlint-disable-next-line import/no-unassigned-import -- registers the cards under test
import "./railCards";

const SERVER: GuacServer = {
  id: "srv",
  name: "Work desktops",
  url: "https://desktops.example/",
  stay_signed_in: false,
  can_stay_signed_in: true,
  clipboard: "Both",
  state: { kind: "SignedIn", username: "ben" },
};
const C: GuacConnection = {
  id: "1",
  data_source: "postgresql",
  name: "Office RDP",
  protocol: "rdp",
  groups: [],
  active: 2,
  shared_views: [],
  pool: null,
};
const titles = () => [...document.querySelectorAll(".rcard-title")].map((t) => t.textContent);

beforeEach(() => {
  useUi.setState({ railOpen: true, cardsOpen: null });
  useRailPrefs.setState({ collapsed: {}, order: [], hidden: {} });
});
const REMOTE_TITLES = ["Active now", "Credentials", "Clipboard"];
const checklist = () => {
  fireEvent.click(screen.getByRole("button", { name: "Cards…" }));
  return screen.getByRole("dialog", { name: "Cards in the rail" });
};

it("a Guacamole connection's details: Active now, Credentials and Clipboard, from what the server says", () => {
  render(<Rail tabId="hosts" hostId={null} forRemote remote={{ server: SERVER, c: C, view: null }} />);
  expect(titles()).toEqual(expect.arrayContaining(["Active now", "Credentials", "Clipboard"]));
  expect(titles()).not.toContain("Recording");
  expect(screen.getByText("2 sessions")).toBeInTheDocument();
  expect(screen.getByText("Held by the server")).toBeInTheDocument();
  expect(screen.getByText("Both ways")).toBeInTheDocument();
});

it("no connection, no Guacamole cards: the remote rail asks for a connection", () => {
  render(<Rail tabId="hosts" hostId={null} forRemote remote={null} />);
  expect(titles()).toEqual([]);
  expect(screen.getByText("Select a connection to see its details")).toBeInTheDocument();
});

it("a saved host's rail and a session's rail never show or list the remote cards (review 8)", () => {
  registerRailCard({ id: "t.any-host", title: "Any host", order: 50, render: () => "here" });
  onTestFinished(() => unregisterRailCard("t.any-host"));
  useHosts.setState({
    hosts: [
      {
        id: "h1",
        label: "web",
        folder: [],
        hostname: "web.example",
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
      },
    ],
  });
  const { unmount } = render(<Rail tabId="hosts" hostId="h1" />);
  expect(titles()).toContain("Any host");
  for (const t of REMOTE_TITLES) expect(titles()).not.toContain(t);
  const dlg = checklist();
  for (const t of REMOTE_TITLES) expect(within(dlg).queryByRole("checkbox", { name: t })).toBeNull();
  unmount();
  useUi.setState({ cardsOpen: null });
  const s = { id: "s1", hostId: "h1", title: "web", status: "connected" } as never;
  useSessions.setState({ sessions: { s1: s } } as never);
  render(<Rail tabId="t1" hostId="h1" session={s} />);
  for (const t of REMOTE_TITLES) expect(titles()).not.toContain(t);
});

it("the remote rail lists only the remote cards in Cards…, and counts only its own hidden ones (review 8)", () => {
  // Two host cards hidden: not this rail's to count.
  useRailPrefs.setState({ hidden: { "core.tunnels": true, "core.login": true } });
  render(<Rail tabId="hosts" hostId={null} forRemote remote={{ server: SERVER, c: C, view: null }} />);
  expect(screen.queryByText(/hidden card/)).toBeNull();
  const dlg = checklist();
  for (const t of REMOTE_TITLES) expect(within(dlg).getByRole("checkbox", { name: t })).toBeInTheDocument();
  expect(within(dlg).queryByRole("checkbox", { name: "Tunnels" })).toBeNull();
  fireEvent.click(within(dlg).getByRole("checkbox", { name: "Clipboard" }));
  expect(screen.getByText("1 hidden card")).toBeInTheDocument();
  expect(titles()).not.toContain("Clipboard");
});

it("an unknown count of sessions says so", () => {
  render(
    <Rail tabId="hosts" hostId={null} forRemote remote={{ server: SERVER, c: { ...C, active: null }, view: null }} />,
  );
  expect(screen.getByText("unknown")).toBeInTheDocument();
});

it("a host's cards (an extension's, anything over SSH) never show for a remote connection", () => {
  registerRailCard({ id: "t.host-only", title: "Processes", order: 50, render: () => "top 5" });
  try {
    render(<Rail tabId="hosts" hostId={null} forRemote remote={{ server: SERVER, c: C, view: null }} />);
    expect(titles()).not.toContain("Processes");
  } finally {
    unregisterRailCard("t.host-only");
  }
});

it("the foot's Open opens the connection, and is disabled with the reason for a pool", async () => {
  const open = vi.fn();
  const { rerender } = render(
    <Rail
      tabId="hosts"
      hostId={null}
      forRemote
      remote={{ server: SERVER, c: C, view: null }}
      action={{ label: "Open", onClick: open, why: null }}
    />,
  );
  await userEvent.click(screen.getByRole("button", { name: "Open" }));
  expect(open).toHaveBeenCalled();
  rerender(
    <Rail
      tabId="hosts"
      hostId={null}
      forRemote
      remote={{ server: SERVER, c: { ...C, pool: 4 }, view: null }}
      action={{ label: "Open", onClick: open, why: "Hopkeel can't open a pool yet." }}
    />,
  );
  expect(screen.getByRole("button", { name: "Open" })).toBeDisabled();
  expect(screen.getByRole("button", { name: "Open" })).toHaveAttribute("title", "Hopkeel can't open a pool yet.");
});

it("a shared view has no login of its own: no Credentials card", () => {
  render(<Rail tabId="hosts" hostId={null} forRemote remote={{ server: SERVER, c: C, view: "Watch only" }} />);
  expect(titles()).not.toContain("Credentials");
  expect(titles()).toContain("Active now");
});
