import { act, render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, expect, it, vi } from "vitest";

vi.mock("../bindings", () => ({
  commands: { localInfo: async () => ({ os: null, shell: "/bin/sh", home: "/home/me" }) },
}));
vi.mock("../features/prompts/PromptHost", () => ({ PromptHost: () => null }));
vi.mock("../features/tunnels/TunnelHost", () => ({ TunnelHost: () => null }));
vi.mock("../features/vaults/SyncHost", () => ({ SyncHost: () => null }));
vi.mock("../features/remote/RemoteHost", () => ({ RemoteHost: () => null }));
vi.mock("../features/hosts/HostsTab", () => ({ HostsTab: () => <div>hosts-stub</div> }));
vi.mock("../features/hosts/Keychain", () => ({ Keychain: () => null }));
vi.mock("../features/settings/Settings", () => ({ Settings: () => <div>settings-stub</div> }));
// A stand-in terminal: a focusable element inside .xterm, where the real one takes keys.
vi.mock("../features/terminal/TerminalView", () => ({
  TerminalView: () => (
    <div className="xterm">
      <textarea aria-label="Terminal input" />
    </div>
  ),
}));
import { useSidePane } from "../features/sidepane/useSidePane";
import { useRuns } from "../features/snippets/runs";
import { useSessions } from "../state/sessions";
import { onOpenEditor, showEditor, useUi } from "../state/ui";
import { Shell } from "./App";
import { isBrowseFilesShortcut, isNewHostShortcut, isSettingsShortcut } from "./shortcuts";

const ev = (key: string, o: Partial<KeyboardEventInit> = {}) => new KeyboardEvent("keydown", { key, ...o });

afterEach(() => {
  act(() => showEditor(null));
  useSessions.setState({ sessions: {} });
  useRuns.setState({ selected: [] });
  useUi.setState({ active: "hosts" });
});

it("each shortcut needs its exact modifiers, so plain Ctrl+N and Ctrl+E stay with the shell", () => {
  expect(isNewHostShortcut(ev("N", { ctrlKey: true, shiftKey: true }))).toBe(true);
  expect(isNewHostShortcut(ev("n", { ctrlKey: true }))).toBe(false);
  expect(isNewHostShortcut(ev("n", { ctrlKey: true, shiftKey: true, altKey: true }))).toBe(false);
  expect(isBrowseFilesShortcut(ev("E", { ctrlKey: true, shiftKey: true }))).toBe(true);
  expect(isBrowseFilesShortcut(ev("e", { ctrlKey: true }))).toBe(false);
  expect(isSettingsShortcut(ev(",", { ctrlKey: true }))).toBe(true);
  expect(isSettingsShortcut(ev(",", { ctrlKey: true, shiftKey: true }))).toBe(false);
  expect(isSettingsShortcut(ev(",", { metaKey: true }))).toBe(false); // ⌘ is the macOS key only
});

it("Ctrl+Shift+N opens a new host's editor, also with focus in a terminal", async () => {
  const id = useSessions.getState().open({ quick: "a@b" }, "alpha");
  useUi.setState({ active: id });
  // The Hosts tab (stubbed here) opens the editor in the folder you're in; the shortcut asks for it.
  const opened = vi.fn();
  const off = onOpenEditor(opened);
  render(<Shell />);
  await userEvent.click(screen.getByLabelText("Terminal input"));
  await userEvent.keyboard("{Control>}{Shift>}N{/Shift}{/Control}");
  expect(opened).toHaveBeenCalledWith("host", undefined);
  off();
});

it("Ctrl+, opens Settings, and again switches back to it", async () => {
  render(<Shell />);
  await userEvent.keyboard("{Control>},{/Control}");
  expect(screen.getByRole("tab", { name: /Settings/ })).toHaveAttribute("aria-selected", "true");
  await userEvent.click(screen.getByRole("tab", { name: /Hosts/ }));
  await userEvent.keyboard("{Control>},{/Control}");
  expect(screen.getAllByRole("tab", { name: /Settings/ })).toHaveLength(1);
  expect(screen.getByRole("tab", { name: /Settings/ })).toHaveAttribute("aria-selected", "true");
});

it("no shortcut fires inside the editor flyover or under an open dialog", async () => {
  render(<Shell />);
  act(() => showEditor({ kind: "host", id: null, folder: [] }));
  screen.getByRole("dialog", { name: "New host" }).focus();
  await userEvent.keyboard("{Control>},{/Control}");
  expect(screen.queryByRole("tab", { name: /Settings/ })).toBeNull();
  act(() => showEditor(null));
  const dlg = document.createElement("div");
  dlg.setAttribute("role", "dialog");
  dlg.setAttribute("data-open", "");
  document.body.append(dlg);
  const opened = vi.fn();
  const off = onOpenEditor(opened);
  await userEvent.keyboard("{Control>},{/Control}{Control>}{Shift>}N{/Shift}{/Control}");
  expect(screen.queryByRole("tab", { name: /Settings/ })).toBeNull();
  expect(opened).not.toHaveBeenCalled();
  off();
  dlg.remove();
});

it("Ctrl+Shift+E shows Files beside the active host session, and does nothing on a Local tab", async () => {
  const local = useSessions.getState().open({ local: true }, "This device");
  const ssh = useSessions.getState().open({ hostId: "h1" }, "prod-db");
  useSessions.getState().markUp(ssh, "b1");
  useUi.setState({ active: local });
  render(<Shell />);
  await userEvent.click(screen.getAllByLabelText("Terminal input")[0] as HTMLElement);
  await userEvent.keyboard("{Control>}{Shift>}E{/Shift}{/Control}");
  expect(useSidePane.getState().tabs[local]?.open ?? false).toBe(false);
  expect(Object.keys(useSessions.getState().sessions)).toHaveLength(2);
  act(() => useUi.setState({ active: ssh }));
  await userEvent.keyboard("{Control>}{Shift>}E{/Shift}{/Control}");
  expect(useSidePane.getState().tabs[ssh]).toMatchObject({ open: true, regions: [{ viewId: "core.files" }] });
});

it("no shortcut fires while a menu is open: its keys are the menu's", async () => {
  render(<Shell />);
  const menu = document.createElement("div");
  menu.setAttribute("role", "menu");
  menu.setAttribute("data-open", "");
  document.body.append(menu);
  await userEvent.keyboard("{Control>},{/Control}");
  expect(screen.queryByRole("tab", { name: /Settings/ })).toBeNull();
  menu.remove();
});

it("a remote desktop that captures the keyboard gets the app's shortcuts too; without capture the app keeps them", async () => {
  const opened = vi.fn();
  const off = onOpenEditor(opened);
  render(
    <div>
      <Shell />
      <textarea aria-label="Captured desktop" data-keys="captured" />
      <textarea aria-label="Free desktop" />
    </div>,
  );
  await userEvent.click(screen.getByLabelText("Captured desktop"));
  await userEvent.keyboard("{Control>}{Shift>}N{/Shift}{/Control}");
  expect(opened).not.toHaveBeenCalled();
  await userEvent.click(screen.getByLabelText("Free desktop"));
  await userEvent.keyboard("{Control>}{Shift>}N{/Shift}{/Control}");
  expect(opened).toHaveBeenCalledWith("host", undefined);
  off();
});
