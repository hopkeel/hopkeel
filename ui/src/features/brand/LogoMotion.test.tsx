import { act, render, screen } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { tracked, useBusy } from "../../state/busy";
import { useSessions } from "../../state/sessions";
import { setActive } from "../../state/ui";
import { LogoMotion } from "./LogoMotion";
import { WorkingOverlay } from "./WorkingOverlay";

const reduce = (on: boolean) =>
  vi.stubGlobal("matchMedia", (q: string) => ({
    matches: on && q.includes("reduced-motion"),
    addEventListener: () => {},
    removeEventListener: () => {},
  }));
afterEach(() => {
  useBusy.setState({ pending: 0 });
  vi.unstubAllGlobals();
  vi.useRealTimers();
});

const svg = (c: HTMLElement) => c.querySelector("svg.lm");

it("launch plays once from the script's keyframes and freezes on the finished mark", () => {
  const { container } = render(<LogoMotion mode="launch" />);
  const anims = [...container.querySelectorAll("animate")];
  // Line (2), six small dots (4 each), three big dots (2 each), the hollow centre (2 + its fade).
  expect(anims).toHaveLength(2 + 24 + 6 + 3);
  expect(anims.every((a) => a.getAttribute("repeatCount") === null)).toBe(true);
  expect(anims.filter((a) => a.getAttribute("dur") === "4.5s")).toHaveLength(34);
  const bigLeft = container.querySelectorAll("circle")[6];
  expect(bigLeft?.querySelector("animate[attributeName=cx]")?.getAttribute("values")?.endsWith(";30.0")).toBe(true);
  expect(svg(container)).toHaveAttribute("aria-hidden", "true");
});

it("working loops every 6 s", () => {
  const { container } = render(<LogoMotion mode="working" label="Working" />);
  const loops = container.querySelectorAll("animate[repeatCount=indefinite]");
  expect(loops).toHaveLength(2 + 24 + 6 + 2);
  expect([...loops].every((a) => a.getAttribute("dur") === "6s")).toBe(true);
  expect(screen.getByRole("img", { name: "Working" })).toBe(svg(container));
});

it("reduced motion shows the still mark with the pulse class and no SMIL", () => {
  reduce(true);
  const { container } = render(<LogoMotion mode="working" />);
  expect(container.querySelector("animate")).toBeNull();
  expect(svg(container)).toHaveClass("lm-rm");
  expect(svg(container)).toHaveAttribute("data-mode", "still");
});

it("back from working, launch holds the finished mark instead of replaying", () => {
  const { container, rerender } = render(<LogoMotion mode="launch" />);
  rerender(<LogoMotion mode="working" />);
  expect(svg(container)).toHaveAttribute("data-mode", "working");
  rerender(<LogoMotion mode="launch" />);
  expect(svg(container)).toHaveAttribute("data-mode", "still");
  expect(svg(container)).not.toHaveClass("lm-rm");
  expect(container.querySelector("animate")).toBeNull();
});

it("the working overlay appears only for operations slower than 400 ms", async () => {
  vi.useFakeTimers();
  render(<WorkingOverlay />);
  // The status region is always mounted (so the change is announced); only the card shows and hides.
  const status = screen.getByRole("status");
  const card = () => document.querySelector(".working");
  expect(status).toHaveClass("sr");
  expect(status).toHaveTextContent("");
  let finish = () => {};
  let fast = () => {};
  let slow = Promise.resolve();
  let quick = Promise.resolve();
  act(() => {
    slow = tracked(() => new Promise<void>((r) => (finish = r)));
    quick = tracked(() => new Promise<void>((r) => (fast = r)));
  });
  act(() => vi.advanceTimersByTime(100));
  await act(async () => {
    fast();
    await quick;
  });
  expect(card()).not.toBeVisible();
  act(() => vi.advanceTimersByTime(300));
  expect(card()).toBeVisible();
  expect(status).toHaveTextContent("Working…");
  await act(async () => {
    finish();
    await slow;
  });
  expect(card()).not.toBeVisible();
  expect(status).toHaveTextContent("");
});

it("the working overlay never shows over a terminal tab", () => {
  vi.useFakeTimers();
  const id = useSessions.getState().open({ quick: "a@b" }, "a");
  render(<WorkingOverlay />);
  act(() => void tracked(() => new Promise(() => {})));
  act(() => vi.advanceTimersByTime(1000));
  expect(document.querySelector(".working")).not.toBeVisible();
  act(() => setActive("hosts"));
  expect(document.querySelector(".working")).toBeVisible();
  act(() => useSessions.getState().close(id));
});
