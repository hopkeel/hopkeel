import { act, render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, expect, it, vi } from "vitest";
import type { TransferEvent } from "../../bindings";

const commands = vi.hoisted(() => ({
  transferPause: vi.fn(),
  transferResume: vi.fn(),
  transferCancel: vi.fn(),
  transferResolve: vi.fn(),
}));
vi.mock("../../bindings", () => ({ commands }));
vi.mock("@tauri-apps/api/core", () => ({
  Channel: class {
    onmessage: (m: unknown) => void = () => {};
  },
}));
import { Transfers } from "./Transfers";
import { applyTransfer, isTransferEvent, useFiles } from "./useSftp";

const ev = (id: string, state: TransferEvent["state"], label = `${id}.bin`): TransferEvent => ({
  id,
  label,
  dir: "Up",
  state,
});
const put = (e: TransferEvent, batch = "b1") => act(() => applyTransfer("t1", batch, e, "/srv/app/releases"));

beforeEach(() => {
  Object.values(commands).forEach((f) => f.mockReset().mockResolvedValue(null));
  useFiles.setState({ tabs: {}, rows: {} });
});

it("transfer row shows progress and Pause", async () => {
  render(<Transfers tabId="t1" ask who="deploy@prod-db" />);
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
  await userEvent.click(within(strip).getByRole("button", { name: "Pause ↑ app.js" }));
  expect(commands.transferPause).toHaveBeenCalledWith("a");
});

it("a failed transfer shows its message verbatim with Resume and Cancel", async () => {
  render(<Transfers tabId="t1" ask who="deploy@prod-db" />);
  const msg = "The server for this transfer changed; start the transfer again";
  put(ev("a", { type: "Failed", data: msg }, "app.js"));
  expect(screen.getByText(msg)).toBeInTheDocument();
  await userEvent.click(screen.getByRole("button", { name: "Resume ↑ app.js" }));
  expect(commands.transferResume).toHaveBeenCalledWith("a");
  await userEvent.click(screen.getByRole("button", { name: "Cancel ↑ app.js" }));
  expect(commands.transferCancel).toHaveBeenCalledWith("a");
  put(ev("a", { type: "Cancelled" }));
  expect(screen.queryByRole("region", { name: "Transfers" })).toBeNull();
});

it("a done folder with skips stays until dismissed; a clean done leaves", async () => {
  render(<Transfers tabId="t1" ask who="deploy@prod-db" />);
  put(ev("a", { type: "Done", data: { skipped: ["link: symlinks are not uploaded", "dev: special file"] } }));
  expect(screen.getByText("2 skipped")).toBeInTheDocument();
  expect(screen.getByText("link: symlinks are not uploaded")).toBeInTheDocument();
  put(ev("b", { type: "Done", data: { skipped: [] } }));
  expect(screen.queryByText("b.bin")).toBeNull();
  await userEvent.click(screen.getByRole("button", { name: "Dismiss ↑ a.bin" }));
  expect(screen.queryByRole("region", { name: "Transfers" })).toBeNull();
});

it("a refused transfer's error shows in the strip", () => {
  render(<Transfers tabId="t1" ask who="deploy@prod-db" />);
  act(() =>
    useFiles.setState({
      tabs: { t1: { path: "/", host: null, filter: "", hidden: false, rev: 0, note: "already in transfer" } },
    }),
  );
  expect(screen.getByRole("region", { name: "Transfers" })).toHaveTextContent("already in transfer");
});

it("conflict dialog apply-to-all", async () => {
  render(<Transfers tabId="t1" ask who="deploy@prod-db" />);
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
  render(<Transfers tabId="t1" ask who="deploy@prod-db" />);
  put(ev("a", { type: "Failed", data: "cancelled, but its .part was not deleted: busy" }, "app.js"));
  await userEvent.click(screen.getByRole("button", { name: "Resume ↑ app.js" }));
  expect(screen.queryByRole("region", { name: "Transfers" })).toBeNull();
});

it("the conflict dialog waits while this tab may not ask (another tab is active or Files is not showing)", () => {
  render(<Transfers tabId="t1" ask={false} who="deploy@prod-db" />);
  put(ev("a", { type: "Conflict", data: { name: "a.bin", existing_size: 1, existing_mtime: null } }));
  expect(screen.queryByRole("dialog")).toBeNull();
});

it("a download's Done does not list the folder again; an upload's does", () => {
  render(<Transfers tabId="t1" ask who="x" />);
  act(() =>
    applyTransfer("t1", "b", { id: "d", label: "d", dir: "Down", state: { type: "Done", data: { skipped: [] } } }),
  );
  expect(useFiles.getState().tabs.t1?.rev ?? 0).toBe(0);
  act(() =>
    applyTransfer("t1", "b", { id: "u", label: "u", dir: "Up", state: { type: "Done", data: { skipped: [] } } }),
  );
  expect(useFiles.getState().tabs.t1?.rev).toBe(1);
});

it("identical skip reasons each get their own line", () => {
  render(<Transfers tabId="t1" ask who="x" />);
  put(ev("a", { type: "Done", data: { skipped: ["dev: special file", "dev: special file"] } }));
  expect(screen.getAllByText("dev: special file")).toHaveLength(2);
});
