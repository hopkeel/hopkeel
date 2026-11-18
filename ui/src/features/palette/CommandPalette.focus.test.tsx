import { render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { useEffect, useState } from "react";
import { expect, it } from "vitest";
import { Modal } from "../hosts/common";
import { CommandPalette } from "./CommandPalette";
import { registerCommand } from "./commands";

function Harness() {
  const [palette, setPalette] = useState(false);
  const [dialog, setDialog] = useState(false);
  const [pane, setPane] = useState(false);
  useEffect(() => {
    registerCommand({ id: "test.dialog", title: "Zebra test dialog", keywords: [], run: () => setDialog(true) });
    registerCommand({ id: "test.pane", title: "Yak test pane", keywords: [], run: () => setPane(true) });
  }, []);
  return (
    <>
      <button onClick={() => setPalette(true)}>Opener</button>
      {palette && <CommandPalette onClose={() => setPalette(false)} />}
      {/* Like a new terminal tab: focuses itself on mount, outside any dialog. */}
      {pane && <textarea aria-label="Pane" autoFocus />}
      {dialog && (
        <Modal title="Opened by a command" onClose={() => setDialog(false)}>
          <input aria-label="Field" />
        </Modal>
      )}
    </>
  );
}

it("a palette command that opens a dialog leaves focus in that dialog, not on the opener", async () => {
  render(<Harness />);
  await userEvent.click(screen.getByRole("button", { name: "Opener" }));
  await userEvent.type(await screen.findByRole("combobox"), "zebra");
  await userEvent.keyboard("{Enter}");
  const field = await screen.findByRole("textbox", { name: "Field" });
  await waitFor(() => expect(field).toHaveFocus());
  await new Promise((r) => setTimeout(r, 100)); // past the palette's deferred restore and every frame
  expect(field).toHaveFocus();
});

it("closing the palette with Escape returns focus to the opener", async () => {
  render(<Harness />);
  const opener = screen.getByRole("button", { name: "Opener" });
  await userEvent.click(opener);
  await screen.findByRole("combobox");
  await userEvent.keyboard("{Escape}");
  await waitFor(() => expect(opener).toHaveFocus());
});

it("a palette command that focuses something else keeps that focus; the opener does not take it back", async () => {
  render(<Harness />);
  await userEvent.click(screen.getByRole("button", { name: "Opener" }));
  await userEvent.type(await screen.findByRole("combobox"), "yak");
  await userEvent.keyboard("{Enter}");
  const pane = await screen.findByRole("textbox", { name: "Pane" });
  await new Promise((r) => setTimeout(r, 100));
  expect(pane).toHaveFocus();
});
