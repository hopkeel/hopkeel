import { render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, expect, it, vi } from "vitest";
import type { GuacConnection, GuacServer } from "../../bindings";
import { useUi } from "../../state/ui";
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
  share_clipboard: true,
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
  pool: false,
};
const titles = () => [...document.querySelectorAll(".rcard-title")].map((t) => t.textContent);

beforeEach(() => useUi.setState({ railOpen: true }));

it("a Guacamole connection's details: Active now, Credentials and Clipboard, from what the server says", () => {
  render(<Rail tabId="hosts" hostId={null} remote={{ server: SERVER, c: C, view: null }} />);
  expect(titles()).toEqual(expect.arrayContaining(["Active now", "Credentials", "Clipboard"]));
  expect(titles()).not.toContain("Recording");
  expect(screen.getByText("2 sessions")).toBeInTheDocument();
  expect(screen.getByText("Held by the server")).toBeInTheDocument();
  expect(screen.getByText("Both ways")).toBeInTheDocument();
});

it("no connection, no Guacamole cards", () => {
  render(<Rail tabId="hosts" hostId={null} remote={null} />);
  expect(titles()).toEqual([]);
  expect(screen.getByText("Select a host to see its details")).toBeInTheDocument();
});

it("a host's cards (an extension's, anything over SSH) never show for a remote connection", () => {
  registerRailCard({ id: "t.host-only", title: "Processes", order: 50, render: () => "top 5" });
  try {
    render(<Rail tabId="hosts" hostId={null} remote={{ server: SERVER, c: C, view: null }} />);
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
      remote={{ server: SERVER, c: { ...C, pool: true }, view: null }}
      action={{ label: "Open", onClick: open, why: "Hopkeel can't open a pool yet." }}
    />,
  );
  expect(screen.getByRole("button", { name: "Open" })).toBeDisabled();
  expect(screen.getByRole("button", { name: "Open" })).toHaveAttribute("title", "Hopkeel can't open a pool yet.");
});

it("a shared view has no login of its own: no Credentials card", () => {
  render(<Rail tabId="hosts" hostId={null} remote={{ server: SERVER, c: C, view: "Watch only" }} />);
  expect(titles()).not.toContain("Credentials");
  expect(titles()).toContain("Active now");
});
