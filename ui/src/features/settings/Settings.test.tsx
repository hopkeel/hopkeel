import { act, render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, expect, it, vi } from "vitest";
import { SETTINGS_KEY, useSettings } from "../../state/tabs";
import * as theme from "../../theme/theme";
import { THEMES } from "../terminal/themes";
import { Settings } from "./Settings";

beforeEach(() => {
  localStorage.clear();
  useSettings.setState({ restoreTabs: true, connectRestored: "lazy", termTheme: "follow" });
  theme.setTheme("system");
});
const stored = () => JSON.parse(localStorage.getItem(SETTINGS_KEY) ?? "null") as unknown;

it("the restore switch and the connect radio persist on this device", async () => {
  render(<Settings />);
  const sw = screen.getByRole("switch", { name: "Restore open tabs on launch" });
  expect(sw).toHaveAttribute("aria-checked", "true");
  await userEvent.click(sw);
  expect(sw).toHaveAttribute("aria-checked", "false");
  expect(stored()).toEqual({ restoreTabs: false, connectRestored: "lazy", termTheme: "follow" });
  expect(screen.getByRole("radio", { name: /When I open the tab/ })).toBeChecked();
  await userEvent.click(screen.getByRole("radio", { name: /All at once after unlock/ }));
  expect(stored()).toEqual({ restoreTabs: false, connectRestored: "eager", termTheme: "follow" });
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

it("the terminal theme picker persists, is keyboard operable and previews the real themes", async () => {
  render(<Settings />);
  const group = screen.getByRole("radiogroup", { name: "Terminal theme" });
  const radios = within(group).getAllByRole("radio");
  expect(radios.map((r) => r.querySelector(".set-tt-name")?.textContent)).toEqual([
    "Follow app theme",
    "Hopline Dark",
    "Hopline Light",
    "Dim",
    "High contrast dark",
    "High contrast light",
  ]);
  const follow = screen.getByRole("radio", { name: /Follow app theme/ });
  expect(follow).toHaveAttribute("aria-checked", "true");
  expect(radios.map((r) => r.tabIndex)).toEqual([0, -1, -1, -1, -1, -1]);
  // Previews come from the theme definitions; Follow shows what it resolves to now.
  const bg = (r: HTMLElement) => r.querySelector<HTMLElement>(".set-tt-prev")?.style.background;
  expect(bg(follow)).toBe(rgb(THEMES.dark.xterm.background));
  act(() => theme.setTheme("light"));
  expect(bg(follow)).toBe(rgb(THEMES.light.xterm.background));
  expect(bg(screen.getByRole("radio", { name: /High contrast light/ }))).toBe(rgb(THEMES["hc-light"].xterm.background));

  await userEvent.click(screen.getByRole("radio", { name: /^Dim/ }));
  expect(stored()).toMatchObject({ termTheme: "dim" });
  expect(screen.getByRole("radio", { name: /^Dim/ })).toHaveFocus();
  await userEvent.keyboard("{ArrowRight}");
  expect(useSettings.getState().termTheme).toBe("hc-dark");
  expect(screen.getByRole("radio", { name: /High contrast dark/ })).toHaveFocus();
  expect(screen.getByRole("radio", { name: /High contrast dark/ })).toHaveAttribute("tabindex", "0");
  await userEvent.keyboard("{ArrowDown}{ArrowDown}"); // wraps past the last card
  expect(useSettings.getState().termTheme).toBe("follow");
  await userEvent.keyboard("{ArrowUp}{ArrowLeft}");
  expect(useSettings.getState().termTheme).toBe("hc-dark");
  await userEvent.keyboard("{Home}");
  expect(stored()).toMatchObject({ termTheme: "follow" });
  await userEvent.keyboard("{End}");
  expect(stored()).toMatchObject({ termTheme: "hc-light" });
});

const rgb = (hex = "") => `rgb(${[1, 3, 5].map((i) => parseInt(hex.slice(i, i + 2), 16)).join(", ")})`;
