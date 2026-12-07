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
