import { render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, expect, it } from "vitest";
import { setSetting, useSettings } from "../../state/tabs";
import { useHighlights } from "../session/highlight";
import { Highlighting } from "./Highlighting";

beforeEach(() => {
  localStorage.clear();
  useHighlights.setState({
    rules: [{ id: "r1", pattern: "/rank \\d+/", colour: "violet", enabled: false, off: "slow" }],
  });
  setSetting({ finishedNotices: true });
});

it("says once when pattern highlighting isn't available in this window (no rule is blamed)", () => {
  useHighlights.setState({ unavailable: true });
  render(<Highlighting />);
  expect(screen.getByRole("status")).toHaveTextContent("Pattern highlighting isn't available in this window.");
  useHighlights.setState({ unavailable: false });
});

it("adds a word, refuses a bad pattern with its reason, says why a rule is off, and switches the notice", async () => {
  render(<Highlighting />);
  expect(screen.getByText("Turned off: this pattern took too long on one line.")).toBeInTheDocument();
  expect(screen.getByRole("switch", { name: "/rank \\d+/, violet" })).not.toBeChecked();

  const input = screen.getByRole("textbox", { name: "Word or /pattern/" });
  await userEvent.type(input, "/(a+)+/");
  await userEvent.click(screen.getByRole("button", { name: "Add a highlight" }));
  expect(screen.getByRole("alert")).toHaveTextContent(/too long/);
  expect(input).toHaveAttribute("aria-invalid", "true");

  await userEvent.clear(input);
  await userEvent.type(input, "ERROR");
  await userEvent.selectOptions(screen.getByRole("combobox", { name: "Colour" }), "Red");
  await userEvent.type(input, "{Enter}");
  expect(screen.getByRole("switch", { name: "ERROR, red" })).toBeChecked();
  expect(input).toHaveValue("");

  await userEvent.click(screen.getByRole("button", { name: "Remove /rank \\d+/" }));
  expect(useHighlights.getState().rules.map((r) => r.pattern)).toEqual(["ERROR"]);

  const notice = screen.getByRole("switch", {
    name: "Tell me when a long command finishes in a tab I'm not looking at",
  });
  expect(notice).toBeChecked();
  await userEvent.click(notice);
  expect(useSettings.getState().finishedNotices).toBe(false);
});
