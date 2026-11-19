import { render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, expect, it } from "vitest";
import { useSessions, type Session } from "../../state/sessions";
import { ConnectLayer } from "./ConnectLayer";

const closed = (retry: Session["retry"]) =>
  ({
    title: "h",
    hostId: null,
    target: { hostId: null, quick: "a@b" },
    state: "closed",
    progress: [],
    reason: "connection lost",
    error: null,
    attempt: 0,
    warnings: [],
    log: [],
    logStart: 0,
    logOpen: false,
    os: null,
    retry,
  }) as unknown as Session;

function Layer() {
  const s = useSessions((x) => x.sessions.t);
  return s ? <ConnectLayer id="t" s={s} /> : null;
}
beforeEach(() => useSessions.setState({ sessions: {} }));

it("shows the countdown with Cancel and exactly one Reconnect", async () => {
  useSessions.setState({ sessions: { t: closed({ n: 2, at: Date.now() + 4000 }) } });
  render(<Layer />);
  expect(screen.getByText(/Reconnecting in [34] s/)).toBeInTheDocument();
  // The seconds are not inside the live region.
  expect(screen.getByText(/Reconnecting in/).closest('[role="status"]')).toBeNull();
  expect(screen.getAllByRole("button", { name: "Reconnect" })).toHaveLength(1);
  await userEvent.click(screen.getByRole("button", { name: "Cancel reconnect" }));
  expect(screen.queryByText(/Reconnecting in/)).toBeNull();
  expect(screen.getAllByRole("button", { name: "Reconnect" })).toHaveLength(1);
});

it("shows the give-up text with exactly one Reconnect", () => {
  useSessions.setState({ sessions: { t: closed({ n: 6, at: 0 }) } });
  render(<Layer />);
  expect(screen.getByText("Gave up after 6 tries")).toBeInTheDocument();
  expect(screen.getAllByRole("button", { name: "Reconnect" })).toHaveLength(1);
});

const hopFailed = (retry: Session["retry"]) =>
  ({
    ...closed(retry),
    progress: [{ hop_index: 0, label: "b", state: { type: "Failed", data: "refused" } }],
  }) as unknown as Session;

it("an automatic try that failed on a hop shows the countdown in the failure view, with one Retry (ui-a I2)", async () => {
  useSessions.setState({ sessions: { t: hopFailed({ n: 2, at: Date.now() + 4000 }) } });
  render(<Layer />);
  expect(screen.getByText(/Reconnecting in [34] s/)).toBeInTheDocument();
  expect(screen.getAllByRole("button", { name: /^(Retry|Reconnect)$/ })).toHaveLength(1);
  await userEvent.click(screen.getByRole("button", { name: "Cancel reconnect" }));
  expect(screen.queryByText(/Reconnecting in/)).toBeNull();
});

it("the failure view says when the automatic tries gave up (ui-a I2)", () => {
  useSessions.setState({ sessions: { t: hopFailed({ n: 6, at: 0 }) } });
  render(<Layer />);
  expect(screen.getByText("Gave up after 6 tries")).toBeInTheDocument();
  expect(screen.getAllByRole("button", { name: /^(Retry|Reconnect)$/ })).toHaveLength(1);
});
