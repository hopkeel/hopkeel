import { render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, expect, it, vi } from "vitest";

const setup = vi.fn();
vi.mock("../../bindings", () => ({ commands: { setup: (p: string, d: string) => setup(p, d) } }));
import { SetupScreen } from "./SetupScreen";

beforeEach(() => setup.mockReset());

async function fill(a: string, b: string) {
  await userEvent.type(screen.getByLabelText("Passphrase"), a);
  await userEvent.type(screen.getByLabelText("Confirm passphrase"), b);
  await userEvent.click(screen.getByRole("button", { name: /create/i }));
}

it("SetupScreen rejects mismatched or short passphrases", async () => {
  const { unmount } = render(<SetupScreen onDone={() => {}} />);
  await fill("short", "short");
  expect(await screen.findByRole("alert")).toHaveTextContent(/12/);
  unmount();
  render(<SetupScreen onDone={() => {}} />);
  await fill("a-long-enough-pass", "a-long-enough-different");
  expect(await screen.findByRole("alert")).toHaveTextContent(/match/i);
  expect(setup).not.toHaveBeenCalled();
});

it("SetupScreen passes the recovery key up on success", async () => {
  setup.mockResolvedValue("KEY-TEXT");
  const onDone = vi.fn();
  render(<SetupScreen onDone={onDone} />);
  await fill("a-long-enough-pass", "a-long-enough-pass");
  await vi.waitFor(() => expect(onDone).toHaveBeenCalledWith("KEY-TEXT"));
});
