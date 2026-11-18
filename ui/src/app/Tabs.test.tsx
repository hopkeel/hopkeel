import { render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, expect, it, vi } from "vitest";

const mounts = vi.fn(), unmounts = vi.fn();
vi.mock("../features/terminal/TerminalView", async () => {
  const React = await import("react");
  return { TerminalView: ({ sessionId }: { sessionId: string }) => {
    React.useEffect(() => { mounts(sessionId); return () => unmounts(sessionId); }, [sessionId]);
    return <div data-testid={`term-${sessionId}`} />;
  } };
});
vi.mock("../features/hosts/HostsTab", () => ({ HostsTab: () => <div>hosts-stub</div> }));
import { useSessions } from "../state/sessions";
import { Shell } from "./App";

beforeEach(() => useSessions.setState({ sessions: {} }));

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

it("Hosts tab is not closable and arrow keys move between tabs", async () => {
  useSessions.getState().open({ quick: "a@b" });
  render(<Shell />);
  expect(screen.queryByRole("button", { name: /close hosts/i })).toBeNull();
  screen.getByRole("tab", { name: /Hosts/ }).focus();
  await userEvent.keyboard("{ArrowRight}");
  expect(screen.getByRole("tab", { name: /a@b/ })).toHaveFocus();
});
