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

it("the theme is a select of the five themes plus Default, and round-trips", async () => {
  const onChange = vi.fn();
  const { rerender } = render(<TerminalEditor value={null} inherited={null} onChange={onChange} />);
  const select = screen.getByRole("combobox", { name: "Theme" });
  expect([...select.querySelectorAll("option")].map((o) => o.textContent)).toEqual([
    "Default",
    "Hopkeel Dark",
    "Hopkeel Light",
    "Dim",
    "High contrast dark",
    "High contrast light",
  ]);
  await userEvent.selectOptions(select, "High contrast light");
  expect(onChange).toHaveBeenLastCalledWith({ ...EMPTY_TERM, theme: "hc-light" });
  rerender(<TerminalEditor value={{ ...EMPTY_TERM, theme: "hc-light" }} inherited={null} onChange={onChange} />);
  expect(screen.getByRole("combobox", { name: "Theme" })).toHaveValue("hc-light");
  await userEvent.selectOptions(screen.getByRole("combobox", { name: "Theme" }), "Default");
  expect(onChange).toHaveBeenLastCalledWith({ ...EMPTY_TERM, theme: null });
});

it("a stored unknown theme shows as Unknown (uses default) and can be cleared", async () => {
  const onChange = vi.fn();
  render(<TerminalEditor value={{ ...EMPTY_TERM, theme: "custom-x" }} inherited={null} onChange={onChange} />);
  const select = screen.getByRole("combobox", { name: "Theme" });
  expect(select).toHaveValue("custom-x");
  expect(screen.getByRole("option", { name: "Unknown (uses default)" })).toBeInTheDocument();
  await userEvent.selectOptions(select, "Default");
  expect(onChange).toHaveBeenLastCalledWith({ ...EMPTY_TERM, theme: null });
});

it('the pre-theme value "default" shows as Default, not Unknown', () => {
  render(<TerminalEditor value={{ ...EMPTY_TERM, theme: "default" }} inherited={null} onChange={vi.fn()} />);
  expect(screen.getByRole("combobox", { name: "Theme" })).toHaveValue("");
  expect(screen.queryByRole("option", { name: "Unknown (uses default)" })).toBeNull();
});
