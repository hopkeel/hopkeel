import { act, render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, expect, it } from "vitest";
import { useHosts } from "../../state/hosts";
import { useSessions } from "../../state/sessions";
import { setActive, useUi } from "../../state/ui";
import { IdleCard } from "./IdleCard";

let id = "";
beforeEach(() => {
  useSessions.setState({ sessions: {} });
  useHosts.setState({
    hosts: [
      {
        id: "h1",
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
      },
    ],
  });
  [id = ""] = useSessions
    .getState()
    .restore([{ target: { hostId: "h1", quick: null }, title: "prod-db", pinned: false }]);
  setActive("hosts");
});
const state = () => useSessions.getState().sessions[id]?.state;

it("says the tab is restored and not connected, with its route; Enter on the focused Connect starts it", async () => {
  render(<IdleCard sessionId={id} />);
  expect(screen.getByRole("status")).toHaveTextContent("Not connected. This tab was restored");
  expect(screen.getByText("via bastion-eu → db-jump")).toBeInTheDocument();
  act(() => setActive(id));
  expect(screen.getByRole("button", { name: /Connect/ })).toHaveFocus();
  await userEvent.keyboard("{Enter}");
  expect(state()).toBe("connecting");
});

it("Connect starts it; Close tab closes it, and a pinned tab offers no Close", async () => {
  const closed: string[] = [];
  useUi.setState({ closeTab: (x) => void closed.push(x) });
  const { rerender } = render(<IdleCard sessionId={id} />);
  await userEvent.click(screen.getByRole("button", { name: "Close tab" }));
  expect(closed).toEqual([id]);
  act(() => useSessions.getState().setPinned(id, true));
  rerender(<IdleCard sessionId={id} />);
  expect(screen.queryByRole("button", { name: "Close tab" })).toBeNull();
  await userEvent.click(screen.getByRole("button", { name: /Connect/ }));
  expect(state()).toBe("connecting");
});
