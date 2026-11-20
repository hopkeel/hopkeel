import { act, fireEvent, render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, expect, it, vi } from "vitest";
import type { TransferEvent } from "../../bindings";

const commands = vi.hoisted(() => ({
  transferPause: vi.fn(),
  transferResume: vi.fn(),
  transferCancel: vi.fn(),
  transferResolve: vi.fn(),
  sftpUpload: vi.fn(),
  sftpDownload: vi.fn(),
}));
const chans = vi.hoisted(() => ({ list: [] as { onmessage: (m: unknown) => void }[] }));
vi.mock("../../bindings", () => ({ commands }));
vi.mock("@tauri-apps/api/core", () => ({
  Channel: class {
    onmessage: (m: unknown) => void = () => {};
    constructor() {
      chans.list.push(this);
    }
  },
}));
import { Transfers } from "./Transfers";
import { NameDialog } from "./NameDialog";
import { applyTransfer, isTransferEvent, startTransfer, transferAction, useFiles } from "./useSftp";

const ev = (id: string, state: TransferEvent["state"], label = `${id}.bin`): TransferEvent => ({
  id,
  label,
  dir: "Up",
  state,
});
const put = (e: TransferEvent, batch = "b1") =>
  act(() => applyTransfer("t1", batch, e, "/srv/app/releases", e.dir === "Up" ? "deploy@prod-db" : "this device"));

// Opens the Done group unless it already is (a row with skips opens it by itself).
const openDone = async () => {
  const disc = screen.getByRole("button", { name: /^Done \(/ });
  if (disc.getAttribute("aria-expanded") !== "true") await userEvent.click(disc);
};

beforeEach(() => {
  Object.values(commands).forEach((f) => f.mockReset().mockResolvedValue(null));
  useFiles.setState({ tabs: {}, rows: {} });
});

it("transfer row shows progress and Pause", async () => {
  render(<Transfers tabId="t1" ask />);
  expect(screen.queryByRole("region", { name: "Transfers" })).toBeNull();
  put(ev("a", { type: "Running", data: { done: 503_000, total: 812_000 } }, "app.js"));
  put(ev("b", { type: "Queued" }));
  const strip = screen.getByRole("region", { name: "Transfers" });
  expect(strip).toHaveTextContent("1 active · 1 queued");
  const bar = within(strip).getByRole("progressbar", { name: "↑ app.js" });
  expect(bar).toHaveAttribute("aria-valuenow", "62");
  expect(strip).toHaveTextContent("503 KB / 812 KB");
  expect(strip).toHaveTextContent("queued");
  // Not started: an indeterminate bar.
  expect(within(strip).getByRole("progressbar", { name: "↑ b.bin" })).not.toHaveAttribute("aria-valuenow");
  await userEvent.click(within(strip).getByRole("button", { name: "Pause app.js" }));
  expect(commands.transferPause).toHaveBeenCalledWith("a");
});

it("a failed transfer shows its message verbatim with Retry and Cancel", async () => {
  render(<Transfers tabId="t1" ask />);
  const msg = "The server for this transfer changed; start the transfer again";
  put(ev("a", { type: "Failed", data: msg }, "app.js"));
  expect(screen.getByText(msg)).toBeInTheDocument();
  await userEvent.click(screen.getByRole("button", { name: "Retry app.js" }));
  expect(commands.transferResume).toHaveBeenCalledWith("a");
  await userEvent.click(screen.getByRole("button", { name: "Cancel app.js" }));
  expect(commands.transferCancel).toHaveBeenCalledWith("a");
  put(ev("a", { type: "Cancelled" }));
  expect(screen.queryByRole("region", { name: "Transfers" })).toBeNull();
});

it("finished transfers, clean or with skips, wait in the Done group until dismissed", async () => {
  render(<Transfers tabId="t1" ask />);
  put(ev("a", { type: "Done", data: { skipped: ["link: symlinks are not uploaded", "dev: special file"] } }));
  put(ev("b", { type: "Done", data: { skipped: [] } }));
  await openDone();
  expect(screen.getByText("2 skipped")).toBeInTheDocument();
  expect(screen.getByText("link: symlinks are not uploaded")).toBeInTheDocument();
  expect(screen.getByText("↑ b.bin")).toBeInTheDocument();
  await userEvent.click(screen.getByRole("button", { name: "Dismiss a.bin" }));
  expect(screen.queryByText("↑ a.bin")).toBeNull();
  await userEvent.click(screen.getByRole("button", { name: "Dismiss b.bin" }));
  expect(screen.queryByRole("region", { name: "Transfers" })).toBeNull();
});

it("a refused transfer's error shows in the strip", () => {
  render(<Transfers tabId="t1" ask />);
  act(() =>
    useFiles.setState({
      tabs: { t1: { path: "/", host: null, filter: "", hidden: false, rev: 0, note: "already in transfer" } },
    }),
  );
  expect(screen.getByRole("region", { name: "Transfers" })).toHaveTextContent("already in transfer");
});

it("conflict dialog apply-to-all", async () => {
  render(<Transfers tabId="t1" ask />);
  const conflict = { type: "Conflict", data: { name: "a.bin", existing_size: 10, existing_mtime: null } } as const;
  put(ev("a", conflict));
  put(ev("b", { type: "Queued" }));
  put(ev("c", { type: "Queued" }));
  put(ev("z", { type: "Queued" }), "other-batch");
  const dlg = await screen.findByRole("dialog");
  expect(within(dlg).getByRole("heading")).toHaveTextContent("deploy@prod-db: /srv/app/releases/a.bin already exists");
  await userEvent.click(within(dlg).getByRole("checkbox", { name: "Do this for the remaining 2" }));
  await userEvent.click(within(dlg).getByRole("button", { name: "Keep both" }));
  expect(commands.transferResolve).toHaveBeenCalledWith("a", "KeepBoth", true);
});

it("a conflict names the host its transfer started on, not the focused pane's; a download's says this device (ui-a I4)", async () => {
  chans.list = [];
  render(<Transfers tabId="t1" ask />);
  // A split tab: pane A (deploy@a) started the upload; focus has since moved to pane B.
  await startTransfer("t1", "sA", "Up", ["/l/a.bin"], "/srv", "deploy@a");
  const conflict = { type: "Conflict", data: { name: "a.bin", existing_size: 1, existing_mtime: null } } as const;
  act(() => chans.list[0]?.onmessage({ id: "u1", label: "a.bin", dir: "Up", state: conflict }));
  const dlg = await screen.findByRole("dialog");
  expect(within(dlg).getByRole("heading")).toHaveTextContent("deploy@a: /srv/a.bin already exists");
  await userEvent.click(within(dlg).getByRole("button", { name: "Skip" }));
  act(() => useFiles.setState({ rows: {} }));
  await startTransfer("t1", "sB", "Down", ["/srv/b.bin"], "/home/me", "deploy@b");
  act(() =>
    chans.list[1]?.onmessage({
      id: "d1",
      label: "b.bin",
      dir: "Down",
      state: { type: "Conflict", data: { name: "b\u202e.bin", existing_size: 1, existing_mtime: null } },
    }),
  );
  expect(within(await screen.findByRole("dialog")).getByRole("heading")).toHaveTextContent(
    "this device: /home/me/b\\u202e.bin already exists",
  );
});

it("isTransferEvent checks the payload shape", () => {
  expect(isTransferEvent(ev("a", { type: "Running", data: { done: 1, total: 2 } }))).toBe(true);
  expect(isTransferEvent({ id: "a", label: "x", dir: "Up", state: { type: "Running" } })).toBe(false);
  expect(isTransferEvent({ id: "a", label: "x", dir: "Sideways", state: { type: "Queued" } })).toBe(false);
  expect(isTransferEvent({ id: "a", label: "x", dir: "Up", state: { type: "Done", data: { skipped: [1] } } })).toBe(
    false,
  );
});

it("an action on a transfer the backend no longer knows drops its row", async () => {
  commands.transferResume.mockRejectedValue({ kind: "NotFound", message: "transfer not found", details: null });
  render(<Transfers tabId="t1" ask />);
  put(ev("a", { type: "Failed", data: "cancelled, but its .part was not deleted: busy" }, "app.js"));
  await userEvent.click(screen.getByRole("button", { name: "Retry app.js" }));
  expect(screen.queryByRole("region", { name: "Transfers" })).toBeNull();
});

it("the conflict dialog waits while this tab may not ask (another tab is active or Files is not showing)", () => {
  render(<Transfers tabId="t1" ask={false} />);
  put(ev("a", { type: "Conflict", data: { name: "a.bin", existing_size: 1, existing_mtime: null } }));
  expect(screen.queryByRole("dialog")).toBeNull();
});

it("a download's Done does not list the folder again; an upload's does", () => {
  render(<Transfers tabId="t1" ask />);
  act(() =>
    applyTransfer("t1", "b", { id: "d", label: "d", dir: "Down", state: { type: "Done", data: { skipped: [] } } }),
  );
  expect(useFiles.getState().tabs.t1?.rev ?? 0).toBe(0);
  act(() =>
    applyTransfer("t1", "b", { id: "u", label: "u", dir: "Up", state: { type: "Done", data: { skipped: [] } } }),
  );
  expect(useFiles.getState().tabs.t1?.rev).toBe(1);
});

it("identical skip reasons each get their own line", async () => {
  render(<Transfers tabId="t1" ask />);
  put(ev("a", { type: "Done", data: { skipped: ["dev: special file", "dev: special file"] } }));
  await openDone();
  expect(screen.getAllByText("dev: special file")).toHaveLength(2);
});

const list = () => screen.getByRole("group", { name: "Transfer list" });
const btns = () =>
  within(list())
    .getAllByRole("button")
    .map((b) => b.getAttribute("aria-label") ?? b.textContent);
it.each([
  [{ type: "Queued" }, ["Cancel x.bin"]],
  [{ type: "Running", data: { done: 1, total: 2 } }, ["Pause x.bin", "Cancel x.bin"]],
  [{ type: "Conflict", data: { name: "x.bin", existing_size: 1, existing_mtime: null } }, ["Cancel x.bin"]],
  [{ type: "Paused" }, ["Resume x.bin", "Cancel x.bin"]],
  [{ type: "Failed", data: "boom" }, ["Retry x.bin", "Cancel x.bin"]],
] as [TransferEvent["state"], string[]][])("%j row: icon-only buttons with matching titles", (state, names) => {
  render(<Transfers tabId="t1" ask={false} />);
  put(ev("x", state));
  expect(btns()).toEqual(names);
  for (const b of within(list()).getAllByRole("button")) {
    expect(b).toHaveAttribute("title", b.getAttribute("aria-label"));
    expect(b).toHaveTextContent("");
    expect(b.querySelector("svg")).toHaveAttribute("aria-hidden", "true");
  }
});

it("the conflict dialog keeps text buttons", async () => {
  render(<Transfers tabId="t1" ask />);
  put(ev("a", { type: "Conflict", data: { name: "a.bin", existing_size: 1, existing_mtime: null } }));
  const dlg = await screen.findByRole("dialog");
  for (const n of ["Replace", "Keep both", "Skip"])
    expect(within(dlg).getByRole("button", { name: n })).toHaveTextContent(n);
});

it("the note alert's Dismiss is the × icon (A-08 Close / dismiss)", () => {
  render(<Transfers tabId="t1" ask />);
  act(() =>
    useFiles.setState({ tabs: { t1: { path: "/", host: null, filter: "", hidden: false, rev: 0, note: "n" } } }),
  );
  const b = screen.getByRole("button", { name: "Dismiss transfer error" });
  expect(b).toHaveTextContent("");
  expect(b).toHaveAttribute("title", "Dismiss transfer error");
});

it("Cancel is the filled square; a failed row's Retry is the circular arrow, shown without hover", () => {
  render(<Transfers tabId="t1" ask={false} />);
  put(ev("x", { type: "Failed", data: "boom" }));
  const cancel = screen.getByRole("button", { name: "Cancel x.bin" });
  expect(cancel.querySelector("svg")).toHaveAttribute("data-icon", "stop");
  const retry = screen.getByRole("button", { name: "Retry x.bin" });
  expect(retry).toBeVisible();
  expect(retry.querySelector("svg")).toHaveAttribute("data-icon", "refresh");
});

it("dialog button rows carry fv-dlg-actions (nowrap)", async () => {
  render(<NameDialog title="New folder" action="Create" onSubmit={async () => null} onClose={() => {}} />);
  const dlg = await screen.findByRole("dialog");
  expect(within(dlg).getByRole("button", { name: "Create" }).parentElement).toHaveClass("fv-dlg-actions");
});

const run = (done: number, total: number) => ({ type: "Running", data: { done, total } }) as const;
it("header: counts, the aggregate bar over known totals, and Resume all disabled until something is paused (P72)", async () => {
  render(<Transfers tabId="t1" ask />);
  put(ev("a", run(10_000_000, 20_000_000)));
  put(ev("b", run(31_000_000, 46_000_000)));
  put(ev("q", { type: "Queued" }));
  put(ev("f", { type: "Failed", data: "reset" }));
  put(ev("o", run(1, 2)), "b2");
  act(() => applyTransfer("t2", "b9", ev("other", run(1, 2))));
  const strip = screen.getByRole("region", { name: "Transfers" });
  expect(strip).toHaveTextContent("3 active · 1 queued · 1 failed");
  const agg = within(strip).getByRole("progressbar", { name: "All transfers" });
  // Rows without a known total (queued, failed before any progress) add nothing.
  expect(agg).toHaveAttribute("aria-valuenow", "62");
  // The queued row has no total yet: the label says the percentage covers only the known ones.
  expect(strip).toHaveTextContent("62% of known · 41 MB of 66 MB · 1 sizing…");
  const resume = within(strip).getByRole("button", { name: "Resume all transfers" });
  expect(resume).toBeDisabled();
  await userEvent.click(within(strip).getByRole("button", { name: "Pause all transfers" }));
  expect(commands.transferPause.mock.calls.map((c) => c[0]).sort()).toEqual(["a", "b", "o"]);
  put(ev("a", { type: "Paused" }));
  expect(resume).toBeEnabled();
  await userEvent.click(resume);
  // Only paused rows resume; the failed row keeps its own Retry.
  expect(commands.transferResume.mock.calls).toEqual([["a"]]);
});

it("the aggregate bar is indeterminate (striped) when no transfer has a total yet; failed and done rows add nothing", () => {
  render(<Transfers tabId="t1" ask />);
  put(ev("q", { type: "Queued" }));
  put(ev("f", run(5, 10)));
  put(ev("f", { type: "Failed", data: "reset" }));
  put(ev("d", run(5, 10)));
  put(ev("d", { type: "Done", data: { skipped: [] } }));
  const agg = screen.getByRole("progressbar", { name: "All transfers" });
  expect(agg).not.toHaveAttribute("aria-valuenow");
  expect(agg).toHaveAttribute("data-ind", "true");
  expect(screen.getByRole("progressbar", { name: "↑ q.bin" })).toHaveAttribute("data-ind", "true");
  expect(screen.getByRole("region", { name: "Transfers" })).not.toHaveTextContent("%");
});

it("all sized: a plain percentage", () => {
  render(<Transfers tabId="t1" ask />);
  put(ev("a", run(10_000_000, 20_000_000)));
  expect(screen.getByRole("region", { name: "Transfers" })).toHaveTextContent("50% · 10 MB of 20 MB");
  expect(screen.getByRole("region", { name: "Transfers" })).not.toHaveTextContent("of known");
});

it("speed: hidden after one sample, a moving average after two, cleared on pause", () => {
  let now = 1_000_000;
  const clock = vi.spyOn(Date, "now").mockImplementation(() => now);
  render(<Transfers tabId="t1" ask />);
  put(ev("a", run(503_000, 8_120_000)));
  const detail = () => list().querySelector('[data-row="a"] .fv-tdetail');
  expect(detail()).toHaveTextContent("503 KB / 8.1 MB");
  expect(detail()).not.toHaveTextContent("/s");
  now += 1000;
  put(ev("a", run(4_603_000, 8_120_000)));
  expect(detail()).toHaveTextContent("4.6 MB / 8.1 MB · 4.1 MB/s");
  now += 1000;
  put(ev("a", run(6_503_000, 8_120_000)));
  // Averaged over the window: (6.503 - 0.503) MB over 2 s.
  expect(detail()).toHaveTextContent("· 3.0 MB/s");
  put(ev("a", { type: "Paused" }));
  now += 1000;
  put(ev("a", run(6_700_000, 8_120_000)));
  expect(detail()).not.toHaveTextContent("/s");
  clock.mockRestore();
});

it("a failed row keeps its Retry after Cancel all", async () => {
  render(<Transfers tabId="t1" ask={false} />);
  put(ev("a", run(1, 2)));
  put(ev("f", { type: "Failed", data: "reset" }));
  await userEvent.click(screen.getByRole("button", { name: "Cancel all…" }));
  await userEvent.click(within(await screen.findByRole("dialog")).getByRole("button", { name: "Cancel transfers" }));
  put(ev("a", { type: "Cancelled" }));
  expect(screen.getByRole("button", { name: "Retry f.bin" })).toBeVisible();
  expect(commands.transferCancel.mock.calls).toEqual([["a"]]);
});

it("Cancel all's N is frozen when its confirm opens", async () => {
  render(<Transfers tabId="t1" ask={false} />);
  put(ev("a", run(1, 2)));
  put(ev("b", run(1, 2)));
  await userEvent.click(screen.getByRole("button", { name: "Cancel all…" }));
  await screen.findByRole("dialog", { name: "Cancel 2 transfers?" });
  put(ev("c", { type: "Queued" }));
  const dlg = screen.getByRole("dialog", { name: "Cancel 2 transfers?" });
  await userEvent.click(within(dlg).getByRole("button", { name: "Cancel transfers" }));
  expect(commands.transferCancel.mock.calls.map((c) => c[0]).sort()).toEqual(["a", "b"]);
});

it("Cancel all… confirms with active + queued and leaves failed rows and other tabs alone", async () => {
  render(<Transfers tabId="t1" ask={false} />);
  put(ev("a", run(1, 2)));
  put(ev("p", { type: "Paused" }));
  put(ev("q", { type: "Queued" }));
  put(ev("f", { type: "Failed", data: "reset" }));
  act(() => applyTransfer("t2", "b9", ev("other", run(1, 2))));
  const cancelAll = screen.getByRole("button", { name: "Cancel all…" });
  expect(cancelAll).toHaveTextContent("Cancel all…");
  await userEvent.click(cancelAll);
  const dlg = await screen.findByRole("dialog", { name: "Cancel 3 transfers?" });
  // P76: what cancel does to partial files (transfers.rs discard_part), never "kept".
  expect(dlg).toHaveTextContent(
    "Partial files are deleted. A folder keeps the files already copied and the .part of the one in progress.",
  );
  await userEvent.click(within(dlg).getByRole("button", { name: "Keep transferring" }));
  expect(commands.transferCancel).not.toHaveBeenCalled();
  await userEvent.click(cancelAll);
  const again = await screen.findByRole("dialog", { name: "Cancel 3 transfers?" });
  const go = within(again).getByRole("button", { name: "Cancel transfers" });
  expect(go).toHaveClass("btn-danger");
  expect(go.parentElement).toHaveClass("fv-dlg-actions");
  await userEvent.click(go);
  expect(commands.transferCancel.mock.calls.map((c) => c[0]).sort()).toEqual(["a", "p", "q"]);
});

it("rows put their detail on a second line: bytes, queued, paused, or the failed row's error with its title", () => {
  render(<Transfers tabId="t1" ask />);
  put(ev("a", run(503_000, 812_000)));
  put(ev("q", { type: "Queued" }));
  put(ev("p", run(4_100_000, 9_000_000)));
  put(ev("p", { type: "Paused" }));
  put(ev("f", { type: "Failed", data: "connection reset by peer" }));
  const detail = (id: string) => list().querySelector(`[data-row="${id}"] .fv-tdetail`);
  expect(detail("a")).toHaveTextContent("503 KB / 812 KB");
  expect(detail("q")).toHaveTextContent("queued");
  expect(detail("p")).toHaveTextContent("4.1 MB / 9.0 MB · paused");
  const err = screen.getByRole("alert");
  expect(err).toBe(detail("f"));
  expect(err).toHaveTextContent("connection reset by peer");
  expect(err).toHaveAttribute("title", "connection reset by peer");
  expect(err).toHaveClass("err");
});

it("the Done group collapses and expands, and Dismiss all clears only finished rows", async () => {
  render(<Transfers tabId="t1" ask />);
  put(ev("a", run(1, 2)));
  put(ev("d1", { type: "Done", data: { skipped: [] } }));
  put(ev("d2", { type: "Done", data: { skipped: [] } }));
  const disc = screen.getByRole("button", { name: "Done (2)" });
  expect(disc).toHaveAttribute("aria-expanded", "false");
  expect(screen.queryByText("↑ d1.bin")).toBeNull();
  expect(within(list()).queryByText("↑ d1.bin")).toBeNull();
  await userEvent.click(disc);
  expect(disc).toHaveAttribute("aria-expanded", "true");
  expect(screen.getByText("↑ d1.bin")).toBeInTheDocument();
  await userEvent.click(disc);
  expect(screen.queryByText("↑ d1.bin")).toBeNull();
  const all = screen.getByRole("button", { name: "Dismiss finished transfers" });
  expect(all).toHaveTextContent("");
  await userEvent.click(all);
  expect(screen.queryByRole("button", { name: /^Done/ })).toBeNull();
  expect(within(list()).getByText("↑ a.bin")).toBeInTheDocument();
});

// Second pass B-I2: a row that finished while the confirm was open keeps its Done (and its skips).
it("Cancel all skips a row that finished while its confirm was open, and keeps that row's skips", async () => {
  render(<Transfers tabId="t1" ask={false} />);
  put(ev("a", run(1, 2)));
  put(ev("b", run(1, 2)));
  await userEvent.click(screen.getByRole("button", { name: "Cancel all…" }));
  const dlg = await screen.findByRole("dialog", { name: "Cancel 2 transfers?" });
  put(ev("b", { type: "Done", data: { skipped: ["dev: special file"] } }));
  await userEvent.click(within(dlg).getByRole("button", { name: "Cancel transfers" }));
  expect(commands.transferCancel.mock.calls).toEqual([["a"]]);
  expect(useFiles.getState().rows.b?.state.type).toBe("Done");
});

it("an action whose row reached Done meanwhile does not drop it on NotFound", async () => {
  commands.transferCancel.mockRejectedValue({ kind: "NotFound", message: "transfer", details: null });
  put(ev("a", run(1, 2)));
  const stale = useFiles.getState().rows.a;
  put(ev("a", { type: "Done", data: { skipped: ["x: skipped"] } }));
  if (stale) await act(() => transferAction(stale, "Cancel"));
  expect(useFiles.getState().rows.a?.state.type).toBe("Done");
});

// Second pass B-I3: skips are never hidden in a collapsed group.
it("the Done group says how many rows have skips and opens by itself when one does", () => {
  render(<Transfers tabId="t1" ask />);
  put(ev("d1", { type: "Done", data: { skipped: [] } }));
  expect(screen.getByRole("button", { name: "Done (1)" })).toHaveAttribute("aria-expanded", "false");
  put(ev("d2", { type: "Done", data: { skipped: ["link: symlinks are not uploaded"] } }));
  put(ev("d3", { type: "Done", data: { skipped: [] } }));
  const disc = screen.getByRole("button", { name: "Done (3 · 1 with skips)" });
  expect(disc).toHaveAttribute("aria-expanded", "true");
  expect(screen.getByText("link: symlinks are not uploaded")).toBeInTheDocument();
});

// Second pass B-M6: a failure mounts a new alert node, so it is announced (a role flip often is not).
it("a row that fails mounts a fresh alert node for its error", () => {
  render(<Transfers tabId="t1" ask />);
  put(ev("a", run(1, 2)));
  const before = list().querySelector('[data-row="a"] .fv-tdetail');
  put(ev("a", { type: "Failed", data: "reset" }));
  const alert = screen.getByRole("alert");
  expect(alert).toHaveTextContent("reset");
  expect(alert).not.toBe(before);
});

// Second pass B-M9: a stalled transfer stops showing a speed once its samples are older than the window.
it("a stalled transfer's speed disappears after about 3 s without progress", () => {
  vi.useFakeTimers();
  let now = 1_000_000;
  const clock = vi.spyOn(Date, "now").mockImplementation(() => now);
  render(<Transfers tabId="t1" ask />);
  put(ev("a", run(1_000_000, 9_000_000)));
  now += 1000;
  put(ev("a", run(2_000_000, 9_000_000)));
  const detail = () => list().querySelector('[data-row="a"] .fv-tdetail');
  expect(detail()).toHaveTextContent("/s");
  now += 4000;
  act(() => vi.advanceTimersByTime(4000));
  expect(detail()).not.toHaveTextContent("/s");
  clock.mockRestore();
  vi.useRealTimers();
});

it("a transfer row's context menu has its buttons' actions; Shift+F10 on a button opens it (A-09)", async () => {
  render(<Transfers tabId="t1" ask />);
  put(ev("a", { type: "Running", data: { done: 1, total: 2 } }, "app.js"));
  put(ev("f", { type: "Failed", data: "refused" }, "f.js"));
  const row = (id: string) => document.querySelector<HTMLElement>(`[data-row="${id}"]`) ?? document.body;
  const names = () =>
    within(screen.getByRole("menu"))
      .getAllByRole("menuitem")
      .map((i) => i.textContent);
  fireEvent.contextMenu(row("a"));
  await screen.findByRole("menu", { name: "Actions for ↑ app.js" });
  expect(names()).toEqual(["Pause", "Cancel"]);
  // Cancel deletes the partial file: marked destructive, after a separator.
  expect(screen.getByRole("menuitem", { name: "Cancel" })).toHaveClass("danger");
  expect(within(screen.getByRole("menu")).getAllByRole("separator")).toHaveLength(1);
  await userEvent.keyboard("{Escape}");
  screen.getByRole("button", { name: "Retry f.js" }).focus();
  await userEvent.keyboard("{Shift>}{F10}{/Shift}");
  await screen.findByRole("menu", { name: "Actions for ↑ f.js" });
  expect(names()).toEqual(["Retry", "Cancel"]);
  await userEvent.click(screen.getByRole("menuitem", { name: "Retry" }));
  expect(commands.transferResume).toHaveBeenCalledWith("f");
});
