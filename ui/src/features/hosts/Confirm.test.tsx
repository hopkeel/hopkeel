import { render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { expect, it, vi } from "vitest";
import { Confirm } from "./common";

const field = () => screen.getByRole("textbox", { name: "To confirm, type Ops team" });
const go = () => screen.getByRole("button", { name: "Remove from this computer" });

function ask(onConfirm = vi.fn(async () => null)) {
  render(
    <Confirm
      title="Remove Ops team from this computer?"
      action="Remove from this computer"
      typed="Ops team"
      onConfirm={onConfirm}
      onClose={() => {}}
    />,
  );
  return onConfirm;
}

it("typed_confirm_stays_off_until_the_exact_name_is_typed", async () => {
  const done = ask();
  expect(go()).toBeDisabled();
  await userEvent.type(field(), "Ops te");
  expect(go()).toBeDisabled();
  await userEvent.clear(field());
  await userEvent.type(field(), "ops team");
  expect(go()).toBeDisabled(); // letter case counts
  await userEvent.clear(field());
  await userEvent.type(field(), "  Ops team ");
  expect(go()).toBeEnabled(); // spaces at the ends don't
  await userEvent.click(go());
  expect(done).toHaveBeenCalledTimes(1);
});

it("a_confirm_without_typed_shows_no_field_and_is_on_at_once", () => {
  render(<Confirm title="Delete web-1?" action="Delete host" onConfirm={async () => null} onClose={() => {}} />);
  expect(screen.queryByRole("textbox")).toBeNull();
  expect(screen.getByRole("button", { name: "Delete host" })).toBeEnabled();
});

it("typed_confirm_matches_the_same_letters_however_composed", async () => {
  // "Café" with a precomposed é as the name, typed with e + a combining accent.
  render(<Confirm title="Remove?" action="Remove" typed={"Café"} onConfirm={async () => null} onClose={() => {}} />);
  const input = screen.getByRole("textbox");
  await userEvent.type(input, "Café");
  expect(screen.getByRole("button", { name: "Remove" })).toBeEnabled();
});

it("typed_confirm_with_a_blank_name_never_turns_on", async () => {
  render(<Confirm title="Remove?" action="Remove" typed="   " onConfirm={async () => null} onClose={() => {}} />);
  expect(screen.getByRole("button", { name: "Remove" })).toBeDisabled();
  await userEvent.type(screen.getByRole("textbox"), "   ");
  expect(screen.getByRole("button", { name: "Remove" })).toBeDisabled();
});
