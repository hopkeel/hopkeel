import { act, render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { expect, it } from "vitest";
import { InfoTip } from "./InfoTip";

it("is an icon button named by its label, described by the note, and opens its tooltip on focus", async () => {
  render(<InfoTip label="About one-time codes">Secret sealed in the vault.</InfoTip>);
  const b = screen.getByRole("button", { name: "About one-time codes" });
  expect(b).toHaveAccessibleDescription("Secret sealed in the vault.");
  expect(b).not.toHaveAttribute("title");
  await userEvent.tab();
  expect(b).toHaveFocus();
  await act(async () => {});
  expect(await screen.findByRole("tooltip")).toHaveTextContent("About one-time codesSecret sealed in the vault.");
});
