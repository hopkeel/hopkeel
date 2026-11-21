import { act, render, screen } from "@testing-library/react";
import { beforeEach, expect, it } from "vitest";
import { useSessions } from "../../state/sessions";
import { useSettings, TABS_KEY, restoreTabs, suspendTabs } from "../../state/tabs";
import { useHosts } from "../../state/hosts";
import { answerAsk, useExtStore } from "../../extensions/prefs";
import { applyTransfer, useFiles } from "../files/useSftp";
import { useEdits } from "../files/useEdits";
import { useTunnels } from "../tunnels/store";
import type { TransferEvent, TunnelDto } from "../../bindings";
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

it("a lock posts a notice; a shown extension question is an action item", () => {
  act(() => useUi.setState((s) => ({ locks: s.locks + 1 })));
  expect(items().map((n) => n.title)).toEqual(["Vault locked"]);
  const { unmount } = render(<AskPrompt ext="docker" name="Docker" label="web-01" answer="h9" />);
  expect(screen.getByText("Run Docker on web-01?")).toBeInTheDocument();
  expect(items().find((n) => n.kind === "action")).toMatchObject({
    title: "Allow Docker on web-01?",
    meta: ["Docker"],
  });
  unmount();
});

const xfer = (tab: string, id: string, state: TransferEvent["state"]) =>
  act(() => applyTransfer(tab, "b", { id, label: "app.js", dir: "Up", state }, "/srv", "deploy@prod-db"));
const conflict = { type: "Conflict", data: { name: "app.js", existing_size: 1, existing_mtime: null } } as const;
const kinds = () => items().map((n) => `${n.kind}:${n.title}`);

it("a transfer conflict is an action item with the three answers; leaving Conflict clears it", () => {
  useFiles.setState({ rows: {}, tabs: {}, closing: null });
  const tab = useSessions.getState().open({ quick: "a@b" }, "a@b");
  xfer(tab, "t1", conflict);
  xfer(tab, "t1", conflict);
  expect(kinds()).toEqual(["action:app.js already exists"]);
  expect(items()[0]?.actions.map((a) => a.label)).toEqual(["Replace", "Keep both", "Skip"]);
  xfer(tab, "t1", { type: "Running", data: { done: 0, total: 1 } });
  expect(items()).toEqual([]);
});

it("Failed, Retry, Conflict: the conflict is posted, and a second failure posts again", () => {
  useFiles.setState({ rows: {}, tabs: {}, closing: null });
  const tab = useSessions.getState().open({ quick: "a@b" }, "a@b");
  xfer(tab, "t1", { type: "Failed", data: "lost" });
  expect(kinds()).toEqual(["notice:Upload failed: app.js"]);
  xfer(tab, "t1", { type: "Failed", data: "lost" });
  expect(items()).toHaveLength(1);
  xfer(tab, "t1", conflict);
  expect(kinds()).toEqual(["action:app.js already exists"]);
  xfer(tab, "t1", { type: "Running", data: { done: 0, total: 1 } });
  xfer(tab, "t1", { type: "Failed", data: "lost again" });
  expect(kinds()).toEqual(["notice:Upload failed: app.js"]);
});

it("an extension question outlives its prompt and leaves on the answer", () => {
  useExtStore.setState({ docker: { where: { mode: "ask" } } });
  const { unmount } = render(<AskPrompt ext="docker" name="Docker" label="web-01" answer="h9" />);
  unmount();
  expect(kinds()).toEqual(["action:Allow Docker on web-01?"]);
  render(<AskPrompt ext="docker" name="Docker" label="web-01" answer="h9" />);
  expect(items()).toHaveLength(1);
  act(() => answerAsk("docker", "h9", true));
  expect(items()).toEqual([]);
});

const tunnel = (state: TunnelDto["state"], error: string | null): TunnelDto =>
  ({
    id: "t",
    host_id: "h1",
    label: "db",
    bind_port: 15432,
    target_host: "db",
    target_port: 5432,
    through_host: "bastion-eu",
    state,
    error,
  }) as never; // why: only the fields the notice reads

it("a tunnel that stops on an error is a notice with a one-line, capped reason", () => {
  useTunnels.setState({ rows: [tunnel("up", null)] });
  useTunnels.setState({ rows: [tunnel("error", `port in use\n${"x".repeat(300)}`)] });
  const [n] = items();
  expect(n?.title).toMatch(/^Tunnel 15432 → db:5432 stopped: port in use$/);
  expect(n?.title.length).toBeLessThan(140);
});

it("an edit that saved, and one refused because the server changed, are notices", () => {
  const tab = useSessions.getState().open({ quick: "a@b" }, "a@b");
  const row = (note: string) => ({ tabId: tab, name: "app.conf", editId: "e", note, stopping: false });
  useEdits.setState({ rows: { k: row("editing") } });
  useEdits.setState({ rows: { k: row("saved 10:02") } });
  useEdits.setState({
    rows: { k: row("upload failed: Changed on the server since you opened it; download it again") },
  });
  expect(kinds()).toEqual(["notice:Changed on the server since you opened it", "notice:Edit synced: app.conf"]);
});

it("restoring tabs posts a notice", () => {
  suspendTabs();
  localStorage.setItem(TABS_KEY, JSON.stringify({ tabs: [{ kind: "quick", target: "a@b", pinned: true }], active: 0 }));
  useSettings.setState({ restoreTabs: true, connectRestored: "lazy" });
  useHosts.setState({ hosts: [], loaded: true });
  restoreTabs();
  expect(kinds()).toEqual(["notice:Restored 1 tab · they connect when you open them"]);
});
