import { act, render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, expect, it, vi } from "vitest";

const win = vi.hoisted(() => ({
  minimize: vi.fn(async () => {}),
  toggleMaximize: vi.fn(async () => {}),
  close: vi.fn(async () => {}),
  isMaximized: vi.fn(async () => false),
  onResized: vi.fn(async (_f: () => void) => () => {}),
}));
vi.mock("@tauri-apps/api/window", () => ({ getCurrentWindow: () => win }));
import { WindowButtons } from "./WindowButtons";

beforeEach(() => {
  for (const f of Object.values(win)) f.mockClear();
  win.isMaximized.mockResolvedValue(false);
});

it("calls the window API", async () => {
  render(<WindowButtons />);
  await userEvent.click(screen.getByRole("button", { name: "Minimize" }));
  await userEvent.click(screen.getByRole("button", { name: "Maximize" }));
  await userEvent.click(screen.getByRole("button", { name: "Close window" }));
  expect(win.minimize).toHaveBeenCalledOnce();
  expect(win.toggleMaximize).toHaveBeenCalledOnce();
  expect(win.close).toHaveBeenCalledOnce();
});

it("switches to Restore when the window is maximized", async () => {
  render(<WindowButtons />);
  await screen.findByRole("button", { name: "Maximize" });
  win.isMaximized.mockResolvedValue(true);
  const onResize = win.onResized.mock.calls[0]?.[0];
  await act(async () => onResize?.());
  expect(await screen.findByRole("button", { name: "Restore" })).toBeInTheDocument();
});
