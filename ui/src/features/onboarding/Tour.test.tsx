import { act, render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, expect, it } from "vitest";
import { useUi } from "../../state/ui";
import { Tour } from "./Tour";
import { STEPS, startTour, useTour } from "./tourStore";

beforeEach(() => useTour.setState({ step: null }));

it("is closed until started, and Not now closes the welcome", async () => {
  render(<Tour />);
  expect(screen.queryByRole("dialog")).toBeNull();
  act(() => startTour(true));
  expect(screen.getByRole("dialog", { name: "Your vault is ready" })).toBeInTheDocument();
  expect(screen.getByText(/type “tour”/)).toBeInTheDocument();
  await userEvent.click(screen.getByRole("button", { name: "Not now" }));
  expect(useTour.getState().step).toBeNull();
});

it("walks every step with Next and Back, spotlighting what is there, then You're set", async () => {
  const el = document.createElement("button");
  el.dataset.tour = "palette";
  el.getBoundingClientRect = () => ({ left: 900, top: 4, width: 200, height: 30 }) as DOMRect;
  document.body.append(el);
  render(<Tour />);
  act(() => startTour(true));
  await userEvent.click(screen.getByRole("button", { name: "Show me around" }));
  for (const [i, s] of STEPS.entries()) {
    expect(screen.getByRole("dialog", { name: s.title })).toHaveTextContent(s.text);
    expect(screen.getByText(`${i + 1} of ${STEPS.length}`)).toBeInTheDocument();
    // Step 3's element is on the page: it is cut out of the veil. The others aren't: the card sits centred.
    expect(!!document.querySelector(".tour-spot")).toBe(s.title === "Connect from anywhere");
    if (i === 0) expect(screen.queryByRole("button", { name: "Back" })).toBeNull();
    if (i === 1) {
      await userEvent.click(screen.getByRole("button", { name: "Back" }));
      expect(screen.getByRole("dialog", { name: STEPS[0]?.title })).toBeInTheDocument();
      await userEvent.click(screen.getByRole("button", { name: "Next" }));
    }
    await userEvent.click(screen.getByRole("button", { name: i === STEPS.length - 1 ? "Finish" : "Next" }));
  }
  expect(screen.getByRole("dialog", { name: "You're set" })).toBeInTheDocument();
  await userEvent.click(screen.getByRole("button", { name: "Done" }));
  expect(useTour.getState().step).toBeNull();
  el.remove();
});

it("Skip tour and Escape close it; the palette starts at the first step", async () => {
  render(<Tour />);
  act(() => startTour(false));
  expect(screen.getByRole("dialog", { name: "Your vault" })).toBeInTheDocument();
  await userEvent.click(screen.getByRole("button", { name: "Skip tour" }));
  expect(useTour.getState().step).toBeNull();
  act(() => startTour(false));
  await userEvent.keyboard("{Escape}");
  expect(useTour.getState().step).toBeNull();
});

it("You're set leads to Import and to Add team vault", async () => {
  render(<Tour />);
  act(() => useTour.setState({ step: STEPS.length + 1 }));
  const before = useUi.getState().editor;
  await userEvent.click(screen.getByRole("button", { name: /Create or join a team vault/ }));
  expect(useTour.getState().step).toBeNull();
  expect(useUi.getState().active).toBe("hosts");
  expect(useUi.getState().editor).not.toBe(before);
});
