import { render, screen } from "@testing-library/react";
import { beforeEach, expect, it } from "vitest";
import type { GuacConnection, GuacServer } from "../../bindings";
import { useUi } from "../../state/ui";
import { Rail } from "../rail/Rail";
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
  render(<Rail tabId="hosts" hostId={null} remote={{ server: SERVER, c: C }} />);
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
