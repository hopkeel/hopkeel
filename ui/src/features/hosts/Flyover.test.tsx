import { act, render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { useState } from "react";
import { beforeEach, expect, it, vi } from "vitest";
import { OPEN_DIALOG } from "../prompts/dialog";
import { useUi } from "../../state/ui";
import { Flyover } from "./common";

beforeEach(() => useUi.setState({ flyoverWidth: 480 }));

function Harness({ onClose = () => {} }: { onClose?: () => void }) {
  const [open, setOpen] = useState(false);
  return (
    <>
      <button onClick={() => setOpen(true)}>Edit db-1</button>
      <button>Outside</button>
      {open && (
        <Flyover
          title="Edit db-1"
          onClose={() => {
            onClose();
            setOpen(false);
          }}
          footer={<button className="btn">Cancel</button>}
        >
          <input aria-label="Name" />
        </Flyover>
      )}
    </>
  );
}

it("is a labelled non-modal dialog that takes focus, and the page stays usable", async () => {
  render(<Harness />);
  await userEvent.click(screen.getByRole("button", { name: "Edit db-1" }));
  const dlg = screen.getByRole("dialog", { name: "Edit db-1" });
  expect(dlg).toHaveAttribute("aria-modal", "false");
  expect(dlg).toContainElement(document.activeElement as HTMLElement);
  // Never matches the selector that makes the page inert and blocks Ctrl+W.
  expect(document.querySelector(OPEN_DIALOG)).toBeNull();
  await userEvent.click(screen.getByRole("button", { name: "Outside" }));
  expect(screen.getByRole("button", { name: "Outside" })).toHaveFocus();
  expect(screen.getByRole("dialog", { name: "Edit db-1" })).toBeInTheDocument();
});

it("Esc closes only with focus inside, and focus returns to the invoking control", async () => {
  const onClose = vi.fn();
  render(<Harness onClose={onClose} />);
  const invoker = screen.getByRole("button", { name: "Edit db-1" });
  await userEvent.click(invoker);
  screen.getByRole("button", { name: "Outside" }).focus();
  await userEvent.keyboard("{Escape}");
  expect(onClose).not.toHaveBeenCalled();
  screen.getByLabelText("Name").focus();
  await userEvent.keyboard("{Escape}");
  expect(onClose).toHaveBeenCalledOnce();
  expect(screen.queryByRole("dialog")).toBeNull();
  expect(invoker).toHaveFocus();
});

it("the × is an icon button named Close editor", async () => {
  const onClose = vi.fn();
  render(<Harness onClose={onClose} />);
  await userEvent.click(screen.getByRole("button", { name: "Edit db-1" }));
  await userEvent.click(screen.getByRole("button", { name: "Close editor" }));
  expect(onClose).toHaveBeenCalledOnce();
});

it("the left-edge separator resizes by keyboard within 380 px and 60% of the window, kept in the store", async () => {
  render(<Harness />);
  await userEvent.click(screen.getByRole("button", { name: "Edit db-1" }));
  const sep = screen.getByRole("separator", { name: "Resize editor" });
  expect(sep).toHaveAttribute("aria-valuenow", "480");
  sep.focus();
  await userEvent.keyboard("{ArrowLeft}");
  expect(useUi.getState().flyoverWidth).toBe(496);
  expect(screen.getByRole("dialog")).toHaveStyle({ width: "496px" });
  for (let i = 0; i < 20; i++) await userEvent.keyboard("{ArrowRight}");
  expect(useUi.getState().flyoverWidth).toBe(380);
  act(() => useUi.setState({ flyoverWidth: 5000 }));
  const max = Math.round(window.innerWidth * 0.6);
  expect(sep).toHaveAttribute("aria-valuemax", String(max));
  expect(screen.getByRole("dialog")).toHaveStyle({ width: `${max}px` });
});

it("F6 moves focus between the flyover and the main area", async () => {
  render(<Harness />);
  await userEvent.click(screen.getByRole("button", { name: "Edit db-1" }));
  screen.getByRole("button", { name: "Outside" }).focus();
  await userEvent.keyboard("{F6}");
  expect(screen.getByRole("dialog")).toContainElement(document.activeElement as HTMLElement);
  await userEvent.keyboard("{F6}");
  expect(screen.getByRole("button", { name: "Outside" })).toHaveFocus();
});

it("at a narrow window the separator reports the real clamped width, and follows a resize", async () => {
  const w = window.innerWidth;
  render(<Harness />);
  await userEvent.click(screen.getByRole("button", { name: "Edit db-1" }));
  act(() => {
    window.innerWidth = 500;
    window.dispatchEvent(new Event("resize"));
  });
  const sep = screen.getByRole("separator", { name: "Resize editor" });
  expect(sep).toHaveAttribute("aria-valuemax", "300");
  expect(sep).toHaveAttribute("aria-valuemin", "300");
  expect(sep).toHaveAttribute("aria-valuenow", "300");
  expect(screen.getByRole("dialog")).toHaveStyle({ width: "300px" });
  act(() => {
    window.innerWidth = w;
    window.dispatchEvent(new Event("resize"));
  });
});

// Second pass B-M1: a modal raised over the flyover keeps focus; F6 does nothing while it is open.
it("F6 does nothing while a modal dialog is open", async () => {
  render(<Harness />);
  await userEvent.click(screen.getByRole("button", { name: "Edit db-1" }));
  const name = screen.getByLabelText("Name");
  name.focus();
  const modal = document.createElement("div");
  modal.setAttribute("role", "dialog");
  modal.setAttribute("data-open", "");
  document.body.append(modal);
  await userEvent.keyboard("{F6}");
  expect(name).toHaveFocus();
  modal.remove();
});

// Second pass B-M2: the last place outside may now sit in a hidden tab panel; F6 then goes to the selected tab.
it("F6 skips a last-outside control that is now in a hidden panel", async () => {
  render(
    <>
      <div role="tab" aria-selected="true" tabIndex={0}>
        Current
      </div>
      <div data-testid="panel">
        <button>Old</button>
      </div>
      <Harness />
    </>,
  );
  screen.getByRole("button", { name: "Old" }).focus();
  await userEvent.click(screen.getByRole("button", { name: "Edit db-1" }));
  screen.getByRole("button", { name: "Old" }).focus();
  await userEvent.keyboard("{F6}");
  screen.getByTestId("panel").hidden = true;
  await userEvent.keyboard("{F6}");
  expect(screen.getByRole("tab", { name: "Current" })).toHaveFocus();
});
