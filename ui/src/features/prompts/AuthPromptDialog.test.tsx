import { act, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import type { KiPrompt, PromptKind } from "../../bindings";
import { AuthPromptDialog, SEND_IN } from "./AuthPromptDialog";

type Ki = Extract<PromptKind, { type: "KeyboardInteractive" }>;
const p = (text: string, more: Partial<KiPrompt> = {}): KiPrompt => ({
  text,
  echo: false,
  vault_code: null,
  rejected_note: null,
  ...more,
});
const ki = (prompts: KiPrompt[]): Ki => ({
  type: "KeyboardInteractive",
  hop: "prod-db",
  name: "",
  instructions: "",
  prompts,
});

afterEach(() => vi.useRealTimers());

it("a code from the vault is filled in, announced, and sent after the countdown", async () => {
  vi.useFakeTimers();
  const onSubmit = vi.fn();
  render(<AuthPromptDialog kind={ki([p("Verification code: ", { vault_code: "482913" })])} onSubmit={onSubmit} />);
  expect(screen.getByLabelText("Verification code:")).toHaveValue("482913");
  expect(screen.getByText(`Filled from the vault · sends in ${SEND_IN} s`)).toBeInTheDocument();
  expect(screen.getByRole("button", { name: "Edit code" })).toBeInTheDocument();
  await act(async () => vi.advanceTimersByTimeAsync(150));
  expect(screen.getByRole("status")).toHaveTextContent("Code filled from vault");
  await act(async () => vi.advanceTimersByTimeAsync(1000));
  expect(screen.getByText("Filled from the vault · sends in 1 s")).toBeInTheDocument();
  expect(onSubmit).not.toHaveBeenCalled();
  await act(async () => vi.advanceTimersByTimeAsync(1000));
  expect(onSubmit).toHaveBeenCalledWith(["482913"]);
  expect(onSubmit).toHaveBeenCalledTimes(1);
});

it("Edit code stops the countdown and focuses the code", async () => {
  vi.useFakeTimers();
  const onSubmit = vi.fn();
  render(<AuthPromptDialog kind={ki([p("Verification code: ", { vault_code: "482913" })])} onSubmit={onSubmit} />);
  fireEvent.click(screen.getByRole("button", { name: "Edit code" }));
  const input = screen.getByLabelText("Verification code:");
  expect(input).toHaveFocus();
  expect(screen.queryByText(/sends in/)).toBeNull();
  await act(async () => vi.advanceTimersByTimeAsync(5000));
  expect(onSubmit).not.toHaveBeenCalled();
  fireEvent.change(input, { target: { value: "000111" } });
  fireEvent.click(screen.getByRole("button", { name: "Continue" }));
  expect(onSubmit).toHaveBeenCalledWith(["000111"]);
});

it("with other prompts in the round the code is filled but never sent by itself", async () => {
  vi.useFakeTimers();
  const onSubmit = vi.fn();
  render(
    <AuthPromptDialog
      kind={ki([p("Password: "), p("Verification code: ", { vault_code: "482913" })])}
      onSubmit={onSubmit}
    />,
  );
  expect(screen.getByLabelText("Verification code:")).toHaveValue("482913");
  expect(screen.getByText("Filled from the vault")).toBeInTheDocument();
  expect(screen.queryByText(/sends in/)).toBeNull();
  await act(async () => vi.advanceTimersByTimeAsync(5000));
  expect(onSubmit).not.toHaveBeenCalled();
  expect(screen.getByRole("status")).toHaveTextContent("Code filled from vault");
  fireEvent.change(screen.getByLabelText("Password:"), { target: { value: "pw" } });
  fireEvent.click(screen.getByRole("button", { name: "Continue" }));
  expect(onSubmit).toHaveBeenCalledWith(["pw", "482913"]);
});

it("Send now sends at once; typing also stops the countdown", async () => {
  vi.useFakeTimers();
  const onSubmit = vi.fn();
  const { unmount } = render(
    <AuthPromptDialog kind={ki([p("OTP: ", { vault_code: "12345678" })])} onSubmit={onSubmit} />,
  );
  fireEvent.click(screen.getByRole("button", { name: "Send now" }));
  expect(onSubmit).toHaveBeenCalledWith(["12345678"]);
  await act(async () => vi.advanceTimersByTimeAsync(5000));
  expect(onSubmit).toHaveBeenCalledTimes(1);
  unmount();

  const typed = vi.fn();
  render(<AuthPromptDialog kind={ki([p("OTP: ", { vault_code: "12345678" })])} onSubmit={typed} />);
  fireEvent.change(screen.getByLabelText("OTP:"), { target: { value: "1234567" } });
  await act(async () => vi.advanceTimersByTimeAsync(5000));
  expect(typed).not.toHaveBeenCalled();
});

it("a rejected vault code: the prompt is plain, empty, and says so", () => {
  render(
    <AuthPromptDialog
      kind={ki([p("Verification code: ", { rejected_note: "The code from the vault was rejected" })])}
      onSubmit={() => {}}
    />,
  );
  expect(screen.getByRole("alert")).toHaveTextContent("The code from the vault was rejected");
  expect(screen.getByLabelText(/Verification code:/)).toHaveValue("");
  expect(screen.getByLabelText(/Verification code:/)).toHaveAttribute("type", "password");
  expect(screen.queryByText(/sends in/)).toBeNull();
  expect(screen.getByRole("button", { name: "Continue" })).toBeInTheDocument();
});

it("a code that waited behind another prompt is not sent by itself and can be refreshed", async () => {
  vi.useFakeTimers();
  const onSubmit = vi.fn();
  const onRefresh = vi.fn(async () => "777888");
  render(
    <AuthPromptDialog
      kind={ki([p("Verification code: ", { vault_code: "482913" })])}
      waited
      onRefresh={onRefresh}
      onSubmit={onSubmit}
    />,
  );
  expect(screen.queryByText(/sends in/)).toBeNull();
  expect(screen.getByText(/may have expired/)).toBeInTheDocument();
  await act(async () => vi.advanceTimersByTimeAsync(5000));
  expect(onSubmit).not.toHaveBeenCalled();
  await act(async () => {
    fireEvent.click(screen.getByRole("button", { name: "Refresh code" }));
  });
  expect(onRefresh).toHaveBeenCalledTimes(1);
  expect(screen.getByLabelText("Verification code:")).toHaveValue("777888");
  fireEvent.click(screen.getByRole("button", { name: "Continue" }));
  expect(onSubmit).toHaveBeenCalledWith(["777888"]);
});

it("a failed refresh keeps the code and says so", async () => {
  render(
    <AuthPromptDialog
      kind={ki([p("OTP: ", { vault_code: "482913" })])}
      waited
      onRefresh={async () => Promise.reject(new Error("gone"))}
      onSubmit={() => {}}
    />,
  );
  await act(async () => {
    fireEvent.click(screen.getByRole("button", { name: "Refresh code" }));
  });
  expect(screen.getByLabelText("OTP:")).toHaveValue("482913");
  expect(screen.getByRole("alert")).toHaveTextContent("Could not get the current code");
});
