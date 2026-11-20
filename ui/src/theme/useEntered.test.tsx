import { act, render, screen } from "@testing-library/react";
import { useRef } from "react";
import { expect, it } from "vitest";
import { useEntered } from "./useEntered";

function Box() {
  const ref = useRef<HTMLDivElement>(null);
  const entered = useEntered(ref);
  return (
    <div ref={ref} data-testid="box" data-entered={entered || undefined}>
      <span>child</span>
    </div>
  );
}
const fire = (el: Element, type: string) => act(() => void el.dispatchEvent(new Event(type, { bubbles: true })));

it("marks the element entered when its own entrance ends, not a child's, so a hidden tab shown again won't replay it", () => {
  render(<Box />);
  const box = screen.getByTestId("box");
  fire(screen.getByText("child"), "animationend");
  expect(box).not.toHaveAttribute("data-entered");
  fire(box, "animationend");
  expect(box).toHaveAttribute("data-entered");
});

it("a cancelled entrance (its tab hidden mid-way) counts as entered too", () => {
  render(<Box />);
  fire(screen.getByTestId("box"), "animationcancel");
  expect(screen.getByTestId("box")).toHaveAttribute("data-entered");
});
