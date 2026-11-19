import { act, render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, expect, it, vi } from "vitest";
import { SETTINGS_KEY, useSettings } from "../../state/tabs";
import * as theme from "../../theme/theme";
import { Settings } from "./Settings";

beforeEach(() => {
  localStorage.clear();
  useSettings.setState({ restoreTabs: true, connectRestored: "lazy" });
  theme.setTheme("system");
});
const stored = () => JSON.parse(localStorage.getItem(SETTINGS_KEY) ?? "null") as unknown;

it("the restore switch and the connect radio persist on this device", async () => {
  render(<Settings />);
  const sw = screen.getByRole("switch", { name: "Restore open tabs on launch" });
  expect(sw).toHaveAttribute("aria-checked", "true");
  await userEvent.click(sw);
  expect(sw).toHaveAttribute("aria-checked", "false");
  expect(stored()).toEqual({ restoreTabs: false, connectRestored: "lazy" });
  expect(screen.getByRole("radio", { name: /When I open the tab/ })).toBeChecked();
  await userEvent.click(screen.getByRole("radio", { name: /All at once after unlock/ }));
  expect(stored()).toEqual({ restoreTabs: false, connectRestored: "eager" });
  expect(screen.getByText(/never written to the vault/)).toBeInTheDocument();
});

it("the theme control calls setTheme and follows theme changes made elsewhere", async () => {
  const spy = vi.spyOn(theme, "setTheme");
  render(<Settings />);
  expect(screen.getByRole("button", { name: "System" })).toHaveAttribute("aria-pressed", "true");
  await userEvent.click(screen.getByRole("button", { name: "Dark" }));
  expect(spy).toHaveBeenCalledWith("dark");
  expect(screen.getByRole("button", { name: "Dark" })).toHaveAttribute("aria-pressed", "true");
  act(() => theme.setTheme("light")); // e.g. the palette's Toggle theme
  expect(screen.getByRole("button", { name: "Light" })).toHaveAttribute("aria-pressed", "true");
  spy.mockRestore();
});

it("About shows the version from the Tauri config and the licence", async () => {
  render(<Settings />);
  await userEvent.click(screen.getByRole("button", { name: "About" }));
  expect(screen.getByRole("button", { name: "About" })).toHaveAttribute("aria-current", "page");
  expect(screen.getByText(/^\d+\.\d+\.\d+/)).toBeInTheDocument();
  expect(screen.getByText("Apache-2.0")).toBeInTheDocument();
});
