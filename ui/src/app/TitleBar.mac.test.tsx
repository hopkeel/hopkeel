import { render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, expect, it, vi } from "vitest";

vi.mock("./platform", () => ({ IS_MAC: true, CLOSE_KEY: "⌘W" }));
vi.mock("../features/terminal/TerminalView", () => ({ TerminalView: () => null }));
vi.mock("../features/hosts/HostsTab", () => ({ HostsTab: () => null }));
vi.mock("../features/hosts/Keychain", () => ({ Keychain: () => null }));
import { useSessions } from "../state/sessions";
import { Shell } from "./App";

beforeEach(() => useSessions.setState({ sessions: {} }));

it("macOS: no custom window buttons, ⌘K on the pill", () => {
  render(<Shell />);
  expect(screen.queryByRole("button", { name: "Minimize" })).toBeNull();
  expect(screen.queryByRole("button", { name: "Close window" })).toBeNull();
  expect(screen.getByText("⌘K")).toBeInTheDocument();
});

it("macOS: ⌘W closes the active tab and Ctrl+W does not", async () => {
  useSessions.getState().open({ quick: "a@b" });
  render(<Shell />);
  await userEvent.click(screen.getByRole("tab", { name: /a@b/ }));
  await userEvent.keyboard("{Control>}w{/Control}");
  expect(screen.getByRole("tab", { name: /a@b/ })).toBeInTheDocument();
  await userEvent.keyboard("{Meta>}w{/Meta}");
  expect(screen.queryByRole("tab", { name: /a@b/ })).toBeNull();
});
