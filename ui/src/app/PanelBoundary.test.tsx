import { render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, expect, it, vi } from "vitest";
import { PanelBoundary } from "./PanelBoundary";

let boom = true;
function Bomb() {
  if (boom) throw new Error("render failed");
  return <p>panel content</p>;
}

afterEach(() => vi.restoreAllMocks());

it("contains a render error to its panel and reloads it on request", async () => {
  vi.spyOn(console, "error").mockImplementation(() => {}); // React logs the caught error
  boom = true;
  render(
    <>
      <PanelBoundary>
        <Bomb />
      </PanelBoundary>
      <p>sibling panel</p>
    </>,
  );
  expect(screen.getByRole("alert")).toHaveTextContent("This panel hit an error");
  expect(screen.getByText("sibling panel")).toBeInTheDocument();
  boom = false;
  await userEvent.click(screen.getByRole("button", { name: "Reload panel" }));
  expect(screen.getByText("panel content")).toBeInTheDocument();
  expect(screen.queryByRole("alert")).toBeNull();
});
