import { act, fireEvent, render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, expect, it, vi } from "vitest";

const submit = vi.fn();
const lock = vi.fn(async () => null);
vi.mock("../../bindings", () => ({ commands: { submitUnlockCode: (c: string) => submit(c), lock: () => lock() } }));
import { CodeScreen } from "./CodeScreen";

beforeEach(() => submit.mockReset());
afterEach(() => vi.useRealTimers());

const setup = () => {
  const props = { onUnlocked: vi.fn(), onStartOver: vi.fn(), onRecover: vi.fn() };
  render(<CodeScreen {...props} />);
  return { props, input: screen.getByLabelText("One-time code") };
};

it("typing filters to digits, shows them in the boxes and submits on the sixth digit", async () => {
  submit.mockResolvedValueOnce({ type: "Unlocked" });
  const { props, input } = setup();
  expect(input).toHaveFocus();
  await userEvent.type(input, "12a3");
  expect(input).toHaveValue("123");
  expect(screen.getByRole("button", { name: "Unlock" })).toBeDisabled();
  await userEvent.type(input, "{Backspace}");
  expect(input).toHaveValue("12");
  await userEvent.type(input, "3456");
  expect(submit).toHaveBeenCalledTimes(1);
  expect(submit).toHaveBeenCalledWith("123456");
  await vi.waitFor(() => expect(props.onUnlocked).toHaveBeenCalled());
});

it("a pasted code with spaces is cleaned and submitted", async () => {
  submit.mockResolvedValueOnce({ type: "Unlocked" });
  const { input } = setup();
  await userEvent.click(input);
  await userEvent.paste("482 913");
  expect(submit).toHaveBeenCalledWith("482913");
});

it("a wrong code shows an alert, clears the boxes and keeps focus", async () => {
  submit.mockResolvedValueOnce({ type: "Wrong" });
  const { props, input } = setup();
  await userEvent.type(input, "000000");
  expect(await screen.findByRole("alert")).toHaveTextContent("That code is not correct. Try again.");
  expect(input).toHaveValue("");
  await vi.waitFor(() => expect(input).toHaveFocus());
  expect(input).toHaveAttribute("aria-invalid", "true");
  expect(props.onUnlocked).not.toHaveBeenCalled();
});

it("a lockout disables entry and counts down, then entry comes back", async () => {
  vi.useFakeTimers({ shouldAdvanceTime: true });
  submit.mockResolvedValueOnce({ type: "LockedOut", data: 3 });
  const { input } = setup();
  fireEvent.change(input, { target: { value: "111111" } });
  expect(await screen.findByRole("alert")).toHaveTextContent("Too many wrong codes.");
  expect(screen.getByText("Try again in 3 s.")).toBeInTheDocument();
  expect(input).toBeDisabled();
  await act(async () => {
    await vi.advanceTimersByTimeAsync(1000);
  });
  expect(screen.getByText("Try again in 2 s.")).toBeInTheDocument();
  for (let i = 0; i < 2; i++)
    await act(async () => {
      await vi.advanceTimersByTimeAsync(1000);
    });
  expect(screen.queryByText(/Try again in/)).toBeNull();
  expect(screen.queryByRole("alert")).toBeNull();
  expect(input).not.toHaveAttribute("aria-invalid");
  expect(input).toBeEnabled();
  expect(input).toHaveFocus();
});

it("too many wrong codes start over at the passphrase", async () => {
  submit.mockResolvedValueOnce({ type: "StartOver" });
  const { props, input } = setup();
  await userEvent.type(input, "999999");
  await vi.waitFor(() =>
    expect(props.onStartOver).toHaveBeenCalledWith("Too many wrong codes. Enter your passphrase again."),
  );
});

it("the recovery link opens recovery", async () => {
  const { props } = setup();
  expect(screen.getByText(/Lost your phone\?/)).toBeInTheDocument();
  await userEvent.click(screen.getByRole("button", { name: "Use your recovery key" }));
  expect(props.onRecover).toHaveBeenCalled();
});

it("Use a different passphrase locks and returns to the passphrase screen", async () => {
  const { props } = setup();
  await userEvent.click(screen.getByRole("button", { name: "Use a different passphrase" }));
  expect(lock).toHaveBeenCalledTimes(1);
  await vi.waitFor(() => expect(props.onStartOver).toHaveBeenCalledWith(null));
});

it("a failed lock keeps the code screen and says so", async () => {
  lock.mockRejectedValueOnce({ kind: "Internal", message: "boom", details: null });
  const { props } = setup();
  await userEvent.click(screen.getByRole("button", { name: "Use a different passphrase" }));
  expect(await screen.findByRole("alert")).toHaveTextContent("boom");
  expect(props.onStartOver).not.toHaveBeenCalled();
});
