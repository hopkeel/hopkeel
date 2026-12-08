import { act, fireEvent, render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { useNotices } from "../features/notify/store";
import { ToastHost } from "./ToastHost";
import { FAIL_MS, OK_MS, oneLine, outcome, toast, toastFailed, useToasts } from "./toast";
import { SaveButton, useSave } from "./useSave";

beforeEach(() => {
  useToasts.setState({ list: [] });
  useNotices.setState({ items: [] });
});
afterEach(() => vi.useRealTimers());

const region = () => screen.getByRole("status");

it("stacks toasts in a polite live region, newest at the bottom, and never adds a notice", () => {
  render(<ToastHost />);
  act(() => {
    toast("Saved web-1");
    toast("Moved web-2 to databases");
  });
  expect(region()).toHaveAttribute("aria-live", "polite");
  expect([...region().children].map((c) => c.textContent)).toEqual(["Saved web-1", "Moved web-2 to databases"]);
  expect(useNotices.getState().items).toEqual([]);
});

it("never takes focus", async () => {
  render(
    <>
      <input aria-label="Name" />
      <ToastHost />
    </>,
  );
  const name = screen.getByRole("textbox", { name: "Name" });
  name.focus();
  act(() => toast("Saved web-1"));
  expect(await screen.findByText("Saved web-1")).toBeInTheDocument();
  expect(document.activeElement).toBe(name);
});

it("a success leaves after about 4 s, a failure stays until about 8 s", () => {
  vi.useFakeTimers();
  render(<ToastHost />);
  act(() => {
    toast("Saved web-1");
    toast("Couldn't save web-2: disk full", true);
  });
  act(() => vi.advanceTimersByTime(OK_MS));
  expect(screen.queryByText("Saved web-1")).toBeNull();
  expect(screen.getByText("Couldn't save web-2: disk full")).toBeInTheDocument();
  act(() => vi.advanceTimersByTime(FAIL_MS - OK_MS));
  expect(screen.queryByText(/Couldn't save/)).toBeNull();
});

it("the next edit clears a success but not a failure", () => {
  render(
    <>
      <input aria-label="Name" />
      <ToastHost />
    </>,
  );
  act(() => {
    toast("Saved web-1");
    toast("Couldn't save web-2: disk full", true);
  });
  fireEvent.input(screen.getByRole("textbox", { name: "Name" }), { target: { value: "x" } });
  expect(screen.queryByText("Saved web-1")).toBeNull();
  expect(screen.getByText("Couldn't save web-2: disk full")).toBeInTheDocument();
});

it("a toast is dismissed with its close button", async () => {
  render(<ToastHost />);
  act(() => toast("Couldn't delete web-2: disk full", true));
  await userEvent.click(screen.getByRole("button", { name: "Dismiss Couldn't delete web-2: disk full" }));
  expect(useToasts.getState().list).toEqual([]);
});

it("a failure toast takes the error's first line; a refused value (InvalidInput) gives no toast", () => {
  expect(oneLine("vault is read-only\nat line 2")).toBe("vault is read-only");
  expect(oneLine("x".repeat(300))).toHaveLength(120);
  expect(toastFailed("Couldn't save web-1", { kind: "Io", message: "disk full\nmore", details: null })).toBe(
    "disk full\nmore",
  );
  expect(toastFailed("Couldn't save web-1", { kind: "InvalidInput", message: "name is empty", details: null })).toBe(
    "name is empty",
  );
  expect(outcome(null, "Saved web-1", "Couldn't save web-1")).toBeNull();
  expect(useToasts.getState().list.map((t) => [t.text, t.failed])).toEqual([
    ["Couldn't save web-1: disk full", true],
    ["Saved web-1", false],
  ]);
});

function Form({ work }: { work: () => Promise<unknown> }) {
  const { saving, run } = useSave();
  return (
    <form
      aria-label="Edit"
      onSubmit={(e) => {
        e.preventDefault();
        void run(work);
      }}
    >
      <SaveButton saving={saving} />
    </form>
  );
}

it("Saving… is disabled while the save runs, and a second submit does nothing", async () => {
  let done = () => {};
  const work = vi.fn(() => new Promise<void>((r) => (done = r)));
  render(<Form work={work} />);
  fireEvent.submit(screen.getByRole("form", { name: "Edit" }));
  fireEvent.submit(screen.getByRole("form", { name: "Edit" }));
  expect(await screen.findByRole("button", { name: "Saving…" })).toBeDisabled();
  expect(work).toHaveBeenCalledTimes(1);
  await act(async () => done());
  expect(screen.getByRole("button", { name: "Save" })).toBeEnabled();
});

it("typing in the terminal is not an edit: the success stays", () => {
  render(
    <>
      <div className="xterm">
        <textarea aria-label="Terminal input" />
      </div>
      <ToastHost />
    </>,
  );
  act(() => toast("Saved web-1"));
  fireEvent.input(screen.getByRole("textbox", { name: "Terminal input" }), { target: { value: "l" } });
  expect(screen.getByText("Saved web-1")).toBeInTheDocument();
});
