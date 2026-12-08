import { act, render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, expect, it, vi } from "vitest";
import { SETTINGS_KEY, useSettings } from "../../state/tabs";
import { useUi } from "../../state/ui";
import { LOCAL_DEFAULTS } from "../local/localSettings";
import { useLocalInfo } from "../local/local";
import * as theme from "../../theme/theme";
import { THEMES } from "../terminal/themes";
import { Settings } from "./Settings";
import { useHosts } from "../../state/hosts";
import type { HostSummary } from "../../bindings";

const HOST: HostSummary = {
  id: "",
  label: "",
  folder: [],
  hostname: "10.0.0.1",
  port: 22,
  tags: [],
  chain_labels: [],
  chain_ids: [],
  vault_id: "v",
  totp: false,
  startup_snippet: null,
  username: null,
  identity: null,
  auth: null,
  terminal: null,
};

beforeEach(() => {
  localStorage.clear();
  useSettings.setState({
    restoreTabs: true,
    connectRestored: "lazy",
    termTheme: "follow",
    local: LOCAL_DEFAULTS,
    programTitles: true,
    detectOs: true,
    autoReconnect: false,
    pasteAsk: true,
    pasteSkip: [],
    copyOnSelect: false,
    rightClickPaste: false,
    ligatures: false,
    tabMode: "top",
    barWidth: 300,
    barCollapsed: false,
    expandOnHover: true,
    groupByVault: false,
    vaultColours: {},
    lastVault: null,
    finishedNotices: true,
  });
  theme.setTheme("system");
});
const stored = () => JSON.parse(localStorage.getItem(SETTINGS_KEY) ?? "null") as unknown;

it("the restore switch and the connect radio persist on this device", async () => {
  render(<Settings />);
  const sw = screen.getByRole("switch", { name: "Restore open tabs on launch" });
  expect(sw).toHaveAttribute("aria-checked", "true");
  await userEvent.click(sw);
  expect(sw).toHaveAttribute("aria-checked", "false");
  expect(stored()).toEqual({
    restoreTabs: false,
    connectRestored: "lazy",
    termTheme: "follow",
    local: { shell: "", args: [], cwd: "" },
    programTitles: true,
    detectOs: true,
    autoReconnect: false,
    pasteAsk: true,
    pasteSkip: [],
    copyOnSelect: false,
    rightClickPaste: false,
    ligatures: false,
    tabMode: "top",
    barWidth: 300,
    barCollapsed: false,
    expandOnHover: true,
    groupByVault: false,
    vaultColours: {},
    lastVault: null,
    finishedNotices: true,
  });
  expect(screen.getByRole("radio", { name: /When I open the tab/ })).toBeChecked();
  await userEvent.click(screen.getByRole("radio", { name: /All at once after unlock/ }));
  expect(stored()).toEqual({
    restoreTabs: false,
    connectRestored: "eager",
    termTheme: "follow",
    local: { shell: "", args: [], cwd: "" },
    programTitles: true,
    detectOs: true,
    autoReconnect: false,
    pasteAsk: true,
    pasteSkip: [],
    copyOnSelect: false,
    rightClickPaste: false,
    ligatures: false,
    tabMode: "top",
    barWidth: 300,
    barCollapsed: false,
    expandOnHover: true,
    groupByVault: false,
    vaultColours: {},
    lastVault: null,
    finishedNotices: true,
  });
  expect(screen.getByText(/never written to the vault/)).toBeInTheDocument();
});

it("Settings › Terminal: the paste, copy, right-click and ligature switches persist, and opt-outs can be removed", async () => {
  useHosts.setState({ hosts: [{ ...HOST, id: "h1", label: "db" }], loaded: true });
  useSettings.setState({ pasteSkip: ["h1", "gone"] });
  render(<Settings />);
  const sw = (name: string) => screen.getByRole("switch", { name });
  expect(sw("Ask before pasting multiple lines")).toHaveAttribute("aria-checked", "true");
  for (const name of ["Copy selected text automatically", "Right-click pastes", "Font ligatures"])
    expect(sw(name)).toHaveAttribute("aria-checked", "false");
  await userEvent.click(sw("Ask before pasting multiple lines"));
  await userEvent.click(sw("Copy selected text automatically"));
  await userEvent.click(sw("Right-click pastes"));
  await userEvent.click(sw("Font ligatures"));
  expect(stored()).toMatchObject({ pasteAsk: false, copyOnSelect: true, rightClickPaste: true, ligatures: true });
  // The hosts that no longer ask, by label; a deleted host's entry still shows, so it can be removed.
  const list = screen.getByRole("list", { name: "Hosts that paste without asking" });
  expect(
    within(list)
      .getAllByRole("listitem")
      .map((li) => li.firstChild?.textContent),
  ).toEqual(["db", "Deleted host"]);
  await userEvent.click(within(list).getByRole("button", { name: "Remove db" }));
  expect(stored()).toMatchObject({ pasteSkip: ["gone"] });
});

it("before the host list loads (vault locked), an opt-out shows as an unknown host, not a deleted one", () => {
  useHosts.setState({ hosts: [], loaded: false });
  useSettings.setState({ pasteSkip: ["h1"] });
  render(<Settings />);
  const list = screen.getByRole("list", { name: "Hosts that paste without asking" });
  expect(within(list).getByText("Unknown host (vault locked)")).toBeInTheDocument();
});

it("the font ligatures note says Windows may ask about installed fonts", () => {
  render(<Settings />);
  expect(screen.getByText(/Windows may ask once for permission to read installed fonts\./)).toBeInTheDocument();
});

it("the program titles switch is on by default and persists", async () => {
  render(<Settings />);
  const sw = screen.getByRole("switch", { name: "Show program titles in tabs" });
  expect(sw).toHaveAttribute("aria-checked", "true");
  await userEvent.click(sw);
  expect(sw).toHaveAttribute("aria-checked", "false");
  expect(stored()).toMatchObject({ programTitles: false });
  expect(useSettings.getState().programTitles).toBe(false);
});

it("the remote OS switch is on by default, explains the command, and persists", async () => {
  render(<Settings />);
  const sw = screen.getByRole("switch", { name: "Detect the remote OS" });
  expect(sw).toHaveAttribute("aria-checked", "true");
  expect(screen.getByText("cat /etc/os-release; uname -srm")).toBeInTheDocument();
  expect(screen.getByText(/Turn off for hosts with forced commands or strict auditing/)).toBeInTheDocument();
  await userEvent.click(sw);
  expect(stored()).toMatchObject({ detectOs: false });
  expect(useSettings.getState().detectOs).toBe(false);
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
  expect(screen.getByText(`Hopkeel ${APP_VERSION}`)).toBeInTheDocument();
  expect(screen.getByText("Apache-2.0")).toBeInTheDocument();
});

it("the terminal theme picker persists, is keyboard operable and previews the real themes", async () => {
  render(<Settings />);
  const group = screen.getByRole("radiogroup", { name: "Terminal theme" });
  const radios = within(group).getAllByRole("radio");
  expect(radios.map((r) => r.querySelector(".set-tt-name")?.textContent)).toEqual([
    "Follow app theme",
    "Hopkeel Dark",
    "Hopkeel Light",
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

const localStored = () => {
  const v = stored();
  return typeof v === "object" && v !== null && "local" in v ? v.local : undefined;
};

it("Local terminal: fields save once valid, show their error inline until then, and Use defaults clears them", async () => {
  useLocalInfo.setState({ info: { os: null, shell: "/usr/bin/fish", home: "/home/ana" } });
  render(<Settings />);
  const shell = screen.getByRole("textbox", { name: "Shell" });
  // The detected defaults show as placeholders.
  expect(shell).toHaveAttribute("placeholder", "/usr/bin/fish");
  expect(screen.getByRole("textbox", { name: "Start folder" })).toHaveAttribute("placeholder", "/home/ana");
  await userEvent.type(shell, "zsh");
  expect(shell).toHaveAttribute("aria-invalid", "true");
  expect(screen.getByRole("alert")).toHaveTextContent("Use a full path");
  expect(localStored()).toBeUndefined();
  await userEvent.clear(shell);
  await userEvent.type(shell, "/bin/zsh");
  expect(shell).not.toHaveAttribute("aria-invalid");
  await userEvent.type(screen.getByRole("textbox", { name: "Arguments" }), "-l  -i");
  await userEvent.type(screen.getByRole("textbox", { name: "Start folder" }), "/srv/app");
  expect(localStored()).toEqual({ shell: "/bin/zsh", args: ["-l", "-i"], cwd: "/srv/app" });
  await userEvent.type(screen.getByRole("textbox", { name: "Arguments" }), " " + "a ".repeat(16));
  expect(screen.getByRole("alert")).toHaveTextContent("At most 16 arguments");
  // Saved as typed while valid: the store keeps the last 16-argument list, never the 18.
  expect(localStored()).toEqual({ shell: "/bin/zsh", args: ["-l", "-i", ...Array(14).fill("a")], cwd: "/srv/app" });
  await userEvent.click(screen.getByRole("button", { name: "Use defaults" }));
  expect(localStored()).toEqual(LOCAL_DEFAULTS);
  expect(shell).toHaveValue("");
  expect(screen.queryByRole("alert")).toBeNull();
});

it("a request for the Local terminal section shows General and focuses its shell field", async () => {
  render(<Settings />);
  await userEvent.click(screen.getByRole("button", { name: "About" }));
  expect(screen.queryByRole("textbox", { name: "Shell" })).toBeNull();
  act(() => useUi.setState({ settingsFocus: "local" }));
  expect(screen.getByRole("textbox", { name: "Shell" })).toHaveFocus();
  expect(useUi.getState().settingsFocus).toBeNull();
});

it("General lists the keyboard shortcuts for both platforms", () => {
  render(<Settings />);
  const table = screen.getByRole("table", { name: "Keyboard shortcuts" });
  const row = (action: string) =>
    within(table).getByRole("rowheader", { name: action }).closest("tr")?.textContent?.replace(action, "");
  expect(row("New host")).toBe("Ctrl+Shift+N⌘⇧N");
  expect(row("Settings")).toBe("Ctrl+,⌘,");
  expect(row("Browse files for this host")).toBe("Ctrl+Shift+E⌘⇧E");
  expect(row("Search or connect")).toBe("Ctrl+K⌘K");
});

it("About credits the remote desktop library it includes, with its notice", async () => {
  render(<Settings />);
  await userEvent.click(screen.getByRole("button", { name: "About" }));
  const inc = screen.getByRole("list", { name: "Includes" });
  expect(within(inc).getByText(/Apache Guacamole/)).toBeInTheDocument();
  expect(within(inc).getByText(/guacamole-common-js 1\.6\.0 · Apache License 2\.0/)).toBeInTheDocument();
  expect(within(inc).getByText(/includes software developed at The Apache Software Foundation/)).toBeInTheDocument();
});

it("Remote desktop has its own page, marked Beta", async () => {
  render(<Settings />);
  await userEvent.click(screen.getByRole("button", { name: /Remote desktop/ }));
  expect(screen.getByRole("region", { name: "Remote desktop settings" })).toBeInTheDocument();
});
