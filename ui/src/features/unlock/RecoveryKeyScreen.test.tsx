import { render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { expect, it, vi } from "vitest";
import { RecoveryKeyScreen } from "./RecoveryKeyScreen";

it("RecoveryKeyScreen continue disabled until acknowledged", async () => {
  const onDone = vi.fn();
  render(<RecoveryKeyScreen recoveryKey="AAAA-BBBB" onDone={onDone} />);
  const cont = screen.getByRole("button", { name: /continue/i });
  expect(cont).toBeDisabled();
  await userEvent.click(screen.getByRole("checkbox", { name: /stored it/i }));
  expect(cont).toBeEnabled();
  await userEvent.click(cont);
  expect(onDone).toHaveBeenCalled();
});
