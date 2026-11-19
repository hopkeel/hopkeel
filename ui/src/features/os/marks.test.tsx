import { render } from "@testing-library/react";
import { expect, it } from "vitest";
import { MARKS, type MarkKey } from "./marks";
import { OsGlyph, OsMark } from "./OsGlyph";

const keys = Object.keys(MARKS) as MarkKey[];

it.each(keys)("mark %s: a non-empty path of numbers, pinned source, no colour in the data", (k) => {
  const { path, source, title } = MARKS[k];
  expect(path.length).toBeGreaterThan(20);
  expect(path).toMatch(/^[Mm]/);
  expect(path).not.toMatch(/[^MmLlHhVvCcSsQqTtAaZz0-9.,\s-]/); // commands, numbers and separators only
  expect(path).not.toMatch(/NaN|undefined/);
  expect(source).toBe("simple-icons@16.38.0");
  expect(title).not.toBe("");
});

it("renders one filled currentColor path, aria-hidden, at 16 or 24", () => {
  for (const size of [16, 24] as const) {
    const { container } = render(<OsGlyph glyph={{ shape: "mark", mark: "debian" }} size={size} />);
    const svg = container.querySelector("svg");
    expect(svg).toHaveAttribute("aria-hidden", "true");
    expect(svg).toHaveAttribute("width", String(size));
    expect(svg).toHaveAttribute("fill", "currentColor");
    expect(svg?.querySelectorAll("path")).toHaveLength(1);
    expect(svg?.querySelector("[fill],[stroke]")).toBeNull();
  }
});

it("the status badge rides over a mark", () => {
  const { container } = render(<OsMark glyph={{ shape: "mark", mark: "linux" }} label="x" state="failed" />);
  expect(container.querySelector(".osg > svg path")).not.toBeNull();
  expect(container.querySelector(".osg > .dot")).toHaveAttribute("data-state", "failed");
});
