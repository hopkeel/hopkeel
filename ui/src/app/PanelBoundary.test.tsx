import { render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, expect, it, vi } from "vitest";
import { PanelBoundary } from "./PanelBoundary";

let boom = true;
function Bomb() {
  if (boom) throw new Error("render failed");
  return <button>panel content</button>;
}

afterEach(() => vi.restoreAllMocks());

it("contains a render error to its panel and reloads it on request", async () => {
  vi.spyOn(console, "error").mockImplementation(() => {}); // React logs the caught error
  boom = true;
  render(
    <>
      <div>
        <PanelBoundary>
          <Bomb />
        </PanelBoundary>
      </div>
      <button>sibling panel</button>
    </>,
  );
  expect(screen.getByRole("alert")).toHaveTextContent("This panel hit an error");
  expect(screen.getByText("sibling panel")).toBeInTheDocument();
  boom = false;
  await userEvent.click(screen.getByRole("button", { name: "Reload panel" }));
  // Focus goes into the reloaded panel, not to the document body.
  expect(screen.getByRole("button", { name: "panel content" })).toHaveFocus();
  expect(screen.queryByRole("alert")).toBeNull();
});
