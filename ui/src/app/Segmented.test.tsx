import { render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { useState } from "react";
import { expect, it, vi } from "vitest";
import { Segmented, type SegOption } from "./Segmented";

const OPTS: readonly SegOption<"a" | "b" | "c">[] = [
  { value: "a", label: "Alpha" },
  { value: "b", label: "Beta" },
  { value: "c", label: "Gamma" },
];

function Harness({
  mode,
  start,
  onChange,
}: {
  mode: "radio" | "pressed";
  start?: "a" | "b" | "c";
  onChange?: () => void;
}) {
  const [v, setV] = useState(start);
  return (
    <Segmented
      mode={mode}
      aria-label="Pick"
      options={OPTS}
      value={v}
      onChange={(x) => {
        setV(x);
        onChange?.();
      }}
    />
  );
}

it("radio_arrows_home_and_end_move_the_choice_and_focus_and_wrap", async () => {
  render(<Harness mode="radio" start="a" />);
  const u = userEvent.setup();
  await u.tab();
  expect(screen.getByRole("radio", { name: "Alpha" })).toHaveFocus();
  await u.keyboard("{ArrowRight}");
  expect(screen.getByRole("radio", { name: "Beta" })).toBeChecked();
  expect(screen.getByRole("radio", { name: "Beta" })).toHaveFocus();
  await u.keyboard("{End}");
  expect(screen.getByRole("radio", { name: "Gamma" })).toBeChecked();
  await u.keyboard("{ArrowDown}");
  expect(screen.getByRole("radio", { name: "Alpha" })).toBeChecked();
  await u.keyboard("{ArrowLeft}");
  expect(screen.getByRole("radio", { name: "Gamma" })).toHaveFocus();
  await u.keyboard("{Home}");
  expect(screen.getByRole("radio", { name: "Alpha" })).toBeChecked();
});

it("one_tab_stop_the_chosen_segment_else_the_first", () => {
  const { unmount } = render(<Harness mode="radio" start="b" />);
  expect(screen.getAllByRole("radio").map((r) => r.tabIndex)).toEqual([-1, 0, -1]);
  unmount();
  render(<Harness mode="radio" />);
  expect(screen.getAllByRole("radio").map((r) => r.tabIndex)).toEqual([0, -1, -1]);
});

it("pressed_arrows_move_focus_only_and_enter_presses", async () => {
  const changed = vi.fn();
  render(<Harness mode="pressed" start="a" onChange={changed} />);
  const u = userEvent.setup();
  await u.tab();
  await u.keyboard("{ArrowRight}");
  const beta = screen.getByRole("button", { name: "Beta" });
  expect(beta).toHaveFocus();
  expect(beta).toHaveAttribute("aria-pressed", "false");
  expect(changed).not.toHaveBeenCalled();
  await u.keyboard("{End}");
  expect(screen.getByRole("button", { name: "Gamma" })).toHaveFocus();
  await u.keyboard("{Enter}");
  expect(screen.getByRole("button", { name: "Gamma" })).toHaveAttribute("aria-pressed", "true");
  expect(changed).toHaveBeenCalledTimes(1);
});

it("disabled_segments_take_no_clicks", async () => {
  const onChange = vi.fn();
  render(<Segmented mode="radio" aria-label="Pick" options={OPTS} value="a" onChange={onChange} disabled />);
  await userEvent.click(screen.getByRole("radio", { name: "Beta" }));
  expect(onChange).not.toHaveBeenCalled();
  expect(screen.getByRole("radio", { name: "Beta" })).toBeDisabled();
});
