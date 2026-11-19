import { render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { createRef } from "react";
import { expect, it, vi } from "vitest";
import { IconButton } from "./icons";

it("names the button by its label, matches the tooltip, and hides the svg", async () => {
  const onClick = vi.fn();
  render(<IconButton icon="copy" label="Copy all" onClick={onClick} />);
  const b = screen.getByRole("button", { name: "Copy all" });
  expect(b).toHaveAttribute("title", "Copy all");
  expect(b).toHaveAttribute("type", "button");
  expect(b).toHaveClass("ibtn");
  expect(b).not.toHaveClass("ibtn-bar");
  const svg = b.querySelector("svg");
  expect(svg).toHaveAttribute("aria-hidden", "true");
  expect(svg).toHaveAttribute("width", "14");
  expect(b.textContent).toBe("");
  await userEvent.click(b);
  expect(onClick).toHaveBeenCalledOnce();
});

it("adds the shortcut to the tooltip only, and sizes up in the title bar", () => {
  const ref = createRef<HTMLButtonElement>();
  render(<IconButton ref={ref} icon="add" label="New tab" shortcut="Ctrl+T" bar className="new-tab" />);
  const b = screen.getByRole("button", { name: "New tab" });
  expect(b).toHaveAttribute("title", "New tab (Ctrl+T)");
  expect(b).toHaveClass("ibtn", "ibtn-bar", "new-tab");
  expect(b.querySelector("svg")).toHaveAttribute("width", "16");
  expect(ref.current).toBe(b);
});
