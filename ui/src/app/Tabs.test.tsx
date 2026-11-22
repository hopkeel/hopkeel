import { act, render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, expect, it, vi } from "vitest";

const mounts = vi.fn(),
  unmounts = vi.fn();
vi.mock("../features/terminal/TerminalView", async () => {
  const React = await import("react");
  return {
    TerminalView: ({ sessionId }: { sessionId: string }) => {
      React.useEffect(() => {
        mounts(sessionId);
        return () => unmounts(sessionId);
      }, [sessionId]);
      return <div data-testid={`term-${sessionId}`} />;
    },
  };
});
vi.mock("../features/hosts/HostsTab", () => ({
  HostsTab: ({ onOpenTool }: { onOpenTool: (id: string) => void }) => (
    <button onClick={() => onOpenTool("tool:keychain")}>open keychain</button>
  ),
}));
vi.mock("../features/hosts/Keychain", async () => {
  const React = await import("react");
  return {
    Keychain: () => {
      React.useEffect(() => {
        mounts("keychain");
        return () => unmounts("keychain");
      }, []);
      return <div data-testid="keychain" />;
    },
  };
});
import { listCommands } from "../features/palette/commands";
import { THEMES } from "../features/terminal/themes";
import { useSessions } from "../state/sessions";
import { useSettings } from "../state/tabs";
import { setTheme } from "../theme/theme";
import { useUi } from "../state/ui";
import { Shell } from "./App";

beforeEach(() => {
  mounts.mockReset();
  unmounts.mockReset();
  useSessions.setState({ sessions: {} });
});

it("switching tabs does not unmount a session view", async () => {
  const id = useSessions.getState().open({ quick: "a@b" });
  render(<Shell />);
  expect(mounts).toHaveBeenCalledWith(id);
  await userEvent.click(screen.getByRole("tab", { name: /Hosts/ }));
  expect(screen.getByTestId(`term-${id}`)).not.toBeVisible();
  await userEvent.click(screen.getByRole("tab", { name: /a@b/ }));
  expect(screen.getByTestId(`term-${id}`)).toBeVisible();
  expect(unmounts).not.toHaveBeenCalled();
});

it("Hosts and Keychain tabs are not closable and arrow keys move between tabs", async () => {
  useSessions.getState().open({ quick: "a@b" });
  render(<Shell />);
  expect(screen.queryByRole("button", { name: /close hosts/i })).toBeNull();
  expect(screen.queryByRole("button", { name: /close keychain/i })).toBeNull();
  screen.getByRole("tab", { name: /Hosts/ }).focus();
  await userEvent.keyboard("{ArrowRight}");
  expect(screen.getByRole("tab", { name: "Keychain" })).toHaveFocus();
  await userEvent.keyboard("{ArrowRight}");
  expect(screen.getByRole("tab", { name: /a@b/ })).toHaveFocus();
});

it("close button and middle-click close a session tab; focus returns to Hosts", async () => {
  useSessions.getState().open({ quick: "a@b" });
  useSessions.getState().open({ quick: "c@d" });
  render(<Shell />);
  await userEvent.click(screen.getByRole("tab", { name: /c@d/ }));
  await userEvent.click(screen.getByRole("button", { name: "Close c@d" }));
  expect(screen.queryByRole("tab", { name: /c@d/ })).toBeNull();
  await vi.waitFor(() => expect(screen.getByRole("tab", { name: /Hosts/ })).toHaveFocus());
  const { fireEvent } = await import("@testing-library/react");
  fireEvent(screen.getByRole("tab", { name: /a@b/ }), new MouseEvent("auxclick", { button: 1, bubbles: true }));
  expect(screen.queryByRole("tab", { name: /a@b/ })).toBeNull();
});

it("tab accessible name includes the session state", () => {
  useSessions.getState().open({ quick: "a@b" });
  render(<Shell />);
  expect(screen.getByRole("tab", { name: "Connecting a@b" })).toBeInTheDocument();
});

it("Keychain is a fixed tab: always there, opening it only shows it, and it stays mounted while hidden", async () => {
  render(<Shell />);
  expect(screen.getByRole("tab", { name: "Keychain" })).toHaveAttribute("aria-selected", "false");
  await userEvent.click(screen.getByRole("button", { name: "open keychain" }));
  expect(screen.getByRole("tab", { name: "Keychain" })).toHaveAttribute("aria-selected", "true");
  expect(screen.getAllByRole("tab", { name: "Keychain" })).toHaveLength(1);
  await userEvent.click(screen.getByRole("tab", { name: /Hosts/ }));
  expect(screen.getByTestId("keychain")).not.toBeVisible();
  expect(unmounts).not.toHaveBeenCalledWith("keychain");
});

it("the palette's Close tab closes a tool tab like Ctrl+W and returns focus to Hosts; the Keychain stays", async () => {
  render(<Shell />);
  await userEvent.click(screen.getByRole("button", { name: "open keychain" }));
  const close = () =>
    act(() => {
      void listCommands()
        .find((c) => c.id === "tab.close")
        ?.run();
    });
  close();
  expect(screen.getByRole("tab", { name: "Keychain" })).toHaveAttribute("aria-selected", "true");
  act(() => useUi.getState().openTool("tool:settings"));
  expect(screen.getByRole("tab", { name: "Settings" })).toHaveAttribute("aria-selected", "true");
  close();
  expect(screen.queryByRole("tab", { name: "Settings" })).toBeNull();
  await vi.waitFor(() => expect(screen.getByRole("tab", { name: /Hosts/ })).toHaveFocus());
});

it("a terminal tab carries its theme's frame tokens; only while active does it take the terminal's scheme", async () => {
  setTheme("dark");
  useSettings.setState({ termTheme: "hc-light" });
  const a = useSessions.getState().open({ quick: "a@b" });
  const b = useSessions.getState().open({ quick: "c@d" }); // opened last: active
  render(<Shell />);
  const wrap = (id: string) => document.getElementById(`tab-${id}`)?.parentElement;
  expect(wrap(b)).toHaveAttribute("data-term-scheme", "light");
  expect(wrap(b)?.style.getPropertyValue("--term-bg")).toBe(THEMES["hc-light"].frame.bg);
  expect(wrap(a)?.style.getPropertyValue("--term-bg")).toBe(THEMES["hc-light"].frame.bg);
  expect(wrap(a)).not.toHaveAttribute("data-term-scheme"); // inactive: the app's tab style
  act(() => useSettings.setState({ termTheme: "follow" }));
  expect(wrap(b)).toHaveAttribute("data-term-scheme", "dark");
  expect(wrap(b)?.style.getPropertyValue("--term-fg")).toBe(THEMES.dark.frame.fg);
  expect(screen.getByRole("tab", { name: /Hosts/ }).parentElement).not.toHaveAttribute("style");
});
