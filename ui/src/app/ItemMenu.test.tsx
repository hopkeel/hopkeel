import { act, fireEvent, render, renderHook, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { expect, it } from "vitest";
import { ItemMenu, menuIcon, useItemMenu } from "./ItemMenu";

// Rows with no ⋯ and their menus rendered beside them, not inside (as the Keys table and the Files blank area do).
function List() {
  const m = useItemMenu();
  const ids = ["a", "b"];
  return (
    <>
      {ids.map((id) => (
        <div key={id} role="row" aria-label={`row ${id}`} tabIndex={0} onContextMenu={m.onContextMenu(id)}>
          {id}
        </div>
      ))}
      {ids.map((id) => (
        <ItemMenu
          key={id}
          m={m}
          id={id}
          items={[{ id: "go", label: `Act on ${id}`, onClick: () => {} }]}
          menuLabel={`Menu ${id}`}
        />
      ))}
    </>
  );
}
const open = () => screen.queryAllByRole("menu").filter((x) => !x.hasAttribute("data-closed"));

it("a right-click on the open menu's backdrop opens the menu of the row under the pointer, even with the menu outside its row", async () => {
  render(<List />);
  fireEvent.contextMenu(screen.getByRole("row", { name: "row a" }), { clientX: 10, clientY: 10 });
  await screen.findByRole("menu", { name: "Menu a" });
  const backdrop = document.querySelector("[role=presentation][data-base-ui-inert]");
  expect(backdrop).not.toBeNull();
  const b = screen.getByRole("row", { name: "row b" });
  // jsdom has no hit testing: the backdrop is on top, row b below it.
  document.elementsFromPoint = () => [backdrop as Element, b];
  try {
    fireEvent.contextMenu(backdrop as Element, { clientX: 10, clientY: 40 });
    expect(await screen.findByRole("menu", { name: "Menu b" })).toBeInTheDocument();
    await waitFor(() => expect(open()).toHaveLength(1));
  } finally {
    // @ts-expect-error -- jsdom has no elementsFromPoint; remove the stub so other tests see jsdom as it is
    delete document.elementsFromPoint;
  }
});

it("Esc returns focus to the row the menu opened on", async () => {
  render(<List />);
  const a = screen.getByRole("row", { name: "row a" });
  fireEvent.contextMenu(a);
  await screen.findByRole("menu", { name: "Menu a" });
  await userEvent.keyboard("{Escape}");
  await waitFor(() => expect(a).toHaveFocus());
});

it("a row whose menu another row's replaced knows it, so its close leaves focus in the new menu", () => {
  const { result } = renderHook(() => useItemMenu());
  act(() => result.current.onOpenChange("a")(true));
  expect(result.current.replacedBy("a")).toBe(false);
  const target = document.createElement("div");
  act(() =>
    result.current.onContextMenu("b")({
      target,
      currentTarget: target,
      clientX: 1,
      clientY: 1,
      preventDefault: () => {},
    } as unknown as React.MouseEvent<Element>),
  );
  expect(result.current.replacedBy("a")).toBe(true);
  expect(result.current.replacedBy("b")).toBe(false);
  // a's own close, arriving late, leaves b open.
  act(() => result.current.onOpenChange("a")(false));
  expect(result.current.openFor).toBe("b");
});

it("menuIcon picks a leading icon by the label's verb, and none where no glyph fits", () => {
  expect(menuIcon("Edit host…")).toBe("edit");
  expect(menuIcon("Rename…")).toBe("edit");
  expect(menuIcon("Delete 3 hosts…")).toBe("trash");
  expect(menuIcon("Copy ID")).toBe("copy");
  expect(menuIcon("Connect")).toBe("play");
  expect(menuIcon("Split down")).toBe("panelDown");
  expect(menuIcon("New folder…")).toBe("folderAdd");
  expect(menuIcon("Sync settings…")).toBe("settings");
  expect(menuIcon("Edit folder settings…")).toBe("edit");
  expect(menuIcon("Re-run failed")).toBeNull();
  expect(menuIcon("Rotate…")).toBeNull();
});

it("every item gets the icon slot: its verb's icon, an item's own, or none, with the label and danger tone kept", async () => {
  function One() {
    const m = useItemMenu();
    return (
      <>
        <button onContextMenu={m.onContextMenu()}>row</button>
        <ItemMenu
          m={m}
          menuLabel="Row actions"
          items={[
            { id: "e", label: "Edit…", onClick: () => {} },
            { id: "p", label: "Paste", onClick: () => {} },
            { id: "x", label: "Copy link", icon: null, onClick: () => {} },
            { id: "d", label: "Delete…", danger: true, onClick: () => {} },
          ]}
        />
      </>
    );
  }
  render(<One />);
  fireEvent.contextMenu(screen.getByRole("button", { name: "row" }));
  const menu = await screen.findByRole("menu", { name: "Row actions" });
  const icon = (name: string) =>
    within(menu).getByRole("menuitem", { name }).querySelector(".mi-icon")?.getAttribute("data-icon") ?? null;
  expect(icon("Edit…")).toBe("edit");
  expect(icon("Paste")).toBeNull();
  expect(icon("Copy link")).toBeNull();
  expect(icon("Delete…")).toBe("trash");
  expect(within(menu).getByRole("menuitem", { name: "Delete…" })).toHaveClass("danger");
});
