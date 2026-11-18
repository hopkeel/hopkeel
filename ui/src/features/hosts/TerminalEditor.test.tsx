import { fireEvent, render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { expect, it, vi } from "vitest";
import type { TerminalForm } from "../../bindings";
import { EMPTY_TERM, TerminalEditor, termText } from "./common";

const latin: TerminalForm = { ...EMPTY_TERM, font_size: 12, encoding: "latin1" };

it("summaries leave encoding out", () => {
  expect(termText(latin)).toBe("Size 12");
  expect(termText({ ...EMPTY_TERM, encoding: "latin1" })).toBe("Defaults");
});

it("overriding inherited settings never copies the inherited encoding", () => {
  const onChange = vi.fn();
  render(<TerminalEditor value={null} inherited={latin} onChange={onChange} />);
  fireEvent.change(screen.getByLabelText("Font"), { target: { value: "Fira Code" } });
  expect(onChange).toHaveBeenCalledWith({ ...latin, font_family: "Fira Code", encoding: null });
});

it("a stored non-UTF-8 encoding can be reset to UTF-8", async () => {
  const onChange = vi.fn();
  const { rerender } = render(<TerminalEditor value={latin} inherited={null} onChange={onChange} />);
  await userEvent.click(screen.getByRole("button", { name: "Reset encoding to UTF-8" }));
  expect(onChange).toHaveBeenCalledWith({ ...latin, encoding: null });
  rerender(<TerminalEditor value={{ ...latin, encoding: "UTF-8" }} inherited={null} onChange={onChange} />);
  expect(screen.queryByRole("button", { name: /Reset encoding/ })).toBeNull();
});
