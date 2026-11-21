import { act, render, screen } from "@testing-library/react";
import { beforeEach, expect, it } from "vitest";
import { useSessions } from "../../state/sessions";
import { AskPrompt } from "../../extensions/AskPrompt";
import { useRuns } from "../snippets/runs";
import { useUi } from "../../state/ui";
import { useNotices } from "./store";
// oxlint-disable-next-line import/no-unassigned-import -- starts the watchers under test
import "./sources";

const items = () => useNotices.getState().items;
beforeEach(() => {
  useNotices.setState({ items: [] });
  useSessions.setState({ sessions: {} });
  useRuns.setState({ runs: [] });
});

it("a session that gave up is a notice with Reconnect; reconnecting clears it", () => {
  const id = useSessions.getState().open({ hostId: "h1" }, "edge-proxy");
  act(() => useSessions.getState().applyEvent(id, { type: "Closed", data: { reason: "lost", hop: null } }));
  act(() => useSessions.getState().setRetry(id, { n: 6, at: 0 }));
  const n = items().find((x) => x.title === "Gave up after 6 tries");
  expect(n).toMatchObject({
    kind: "notice",
    source: "edge-proxy",
    actions: [{ label: "Reconnect edge-proxy", icon: "play" }],
  });
  act(() => useSessions.getState().setRetry(id, null));
  expect(items()).toEqual([]);
});

it("a changed host key is an action item that leaves with its session", () => {
  const id = useSessions.getState().open({ hostId: "h1" }, "db-replica");
  act(() => useSessions.getState().fail(id, { kind: "HostKeyMismatch", message: "changed" }));
  expect(items()).toMatchObject([{ kind: "action", actions: [{ label: "Review key" }] }]);
  act(() => useSessions.setState({ sessions: {} }));
  expect(items()).toEqual([]);
});

it("a finished run posts once, with Re-run failed when a host failed", () => {
  const run = { key: 1, runId: "r", command: "df -h /srv", error: null };
  const host = (hostId: string, state: never) => ({ hostId, label: hostId, state, warning: null });
  const running = { type: "Running", data: { warning: null } } as never;
  useRuns.setState({ runs: [{ ...run, hosts: [host("a", running), host("b", running)] }] });
  useRuns.setState({
    runs: [
      {
        ...run,
        hosts: [
          host("a", { type: "Done", data: { exit: 0, signal: null, output: "", truncated: false } } as never),
          host("b", { type: "Failed", data: "no route" } as never),
        ],
      },
    ],
  });
  expect(items()).toMatchObject([
    { title: "df -h /srv finished · 1 of 2 hosts failed", source: "Run", actions: [{ label: "Re-run failed" }] },
  ]);
});

it("a lock posts a notice; an unanswered extension question is an action item while it shows", () => {
  act(() => useUi.setState((s) => ({ locks: s.locks + 1 })));
  expect(items().map((n) => n.title)).toEqual(["Vault locked"]);
  const { unmount } = render(<AskPrompt ext="docker" name="Docker" label="web-01" answer="h9" />);
  expect(screen.getByText("Run Docker on web-01?")).toBeInTheDocument();
  expect(items().find((n) => n.kind === "action")).toMatchObject({
    title: "Allow Docker on web-01?",
    meta: ["Docker"],
  });
  unmount();
  expect(items().some((n) => n.kind === "action")).toBe(false);
});
