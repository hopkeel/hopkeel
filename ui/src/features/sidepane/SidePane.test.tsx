import { act, fireEvent, render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, expect, it } from "vitest";
import { SidePane } from "./SidePane";
import { closeAll, setWidth, togglePane, useSidePane, type PaneState } from "./useSidePane";
import { registerSideView, unregisterSideView, type SideViewCtx } from "./views";

const ctx: SideViewCtx = { tabId: "t1", hostId: "h1", backendId: "b1", route: { Session: "b1" } };
const pane = (id = "t1"): PaneState | undefined => useSidePane.getState().tabs[id];
const IDS = ["test.one", "test.two"];

beforeEach(() => {
  localStorage.clear();
  useSidePane.setState({ tabs: {} });
  registerSideView({
    id: "test.one",
    title: "One",
    order: 1,
    subtitle: () => "/srv",
    render: (c) => <p>one {String(c.maximized)}</p>,
  });
  registerSideView({ id: "test.two", title: "Two", order: 2, render: () => <p>two</p> });
});
afterEach(() => IDS.forEach(unregisterSideView));

const open = () => {
  act(() => togglePane(ctx));
  return render(<SidePane ctx={ctx} tabTitle="prod-db" />);
};
const addView = async (user: ReturnType<typeof userEvent.setup>, name: string) => {
  await user.click(screen.getByRole("button", { name: "+ Add view" }));
  await user.click(await screen.findByRole("menuitem", { name }));
};

it("opens with Add view and lists available views", async () => {
  const user = userEvent.setup();
  open();
  await user.click(screen.getByRole("button", { name: "+ Add view" }));
  expect(await screen.findByRole("menuitem", { name: "One" })).toBeTruthy();
  expect(screen.getByRole("menuitem", { name: "Two" })).toBeTruthy();
});

it("shows a disabled item when no view is available", async () => {
  IDS.forEach(unregisterSideView);
  const user = userEvent.setup();
  open();
  await user.click(screen.getByRole("button", { name: "+ Add view" }));
  const item = await screen.findByRole("menuitem", { name: "No views available yet" });
  expect(item.getAttribute("aria-disabled")).toBe("true");
});

it("keyboard resize clamps 320–1040", () => {
  open();
  const sep = screen.getByRole("separator", { name: "Resize views" });
  expect(sep.getAttribute("aria-valuenow")).toBe("640");
  fireEvent.keyDown(sep, { key: "ArrowLeft" });
  expect(sep.getAttribute("aria-valuenow")).toBe("656");
  for (let i = 0; i < 100; i++) fireEvent.keyDown(sep, { key: "ArrowLeft" });
  expect(sep.getAttribute("aria-valuenow")).toBe("1040");
  for (let i = 0; i < 100; i++) fireEvent.keyDown(sep, { key: "ArrowRight" });
  expect(sep.getAttribute("aria-valuenow")).toBe("320");
});

it("maximize hides canvas and Esc restores", async () => {
  const user = userEvent.setup();
  open();
  await addView(user, "One");
  await addView(user, "Two");
  const btn = screen.getByRole("button", { name: "Maximize One" });
  await user.click(btn);
  expect(pane()?.max).toBe("test.one");
  expect(screen.getByText(/prod-db › One/).textContent).toContain("Esc restores");
  // Hidden by maximize, still mounted (R-19).
  expect(screen.getByText("two").closest("[data-region]")?.hasAttribute("hidden")).toBe(true);
  await user.keyboard("{Escape}");
  expect(pane()?.max).toBeNull();
});

it("Esc is ignored while a menu is open", async () => {
  const user = userEvent.setup();
  open();
  await addView(user, "One");
  await user.click(screen.getByRole("button", { name: "Maximize One" }));
  await user.click(screen.getByRole("button", { name: "+ Add view" }));
  await screen.findByRole("menuitem", { name: "Two" });
  await user.keyboard("{Escape}");
  expect(pane()?.max).toBe("test.one");
});

it("region close removes it and pane closes when last region closes", async () => {
  const user = userEvent.setup();
  open();
  await addView(user, "One");
  await addView(user, "Two");
  await user.click(screen.getByRole("button", { name: "Close One" }));
  expect(pane()?.regions.map((r) => r.viewId)).toEqual(["test.two"]);
  await user.click(screen.getByRole("button", { name: "Close Two" }));
  expect(pane()?.open).toBe(false);
  expect(screen.queryByRole("region", { name: "Views" })).toBeNull();
});

it("Close all views closes the pane", async () => {
  const user = userEvent.setup();
  open();
  await addView(user, "One");
  await user.click(screen.getByRole("button", { name: "Close all views" }));
  expect(pane()?.open).toBe(false);
  act(() => closeAll(ctx));
});

it("width remembered per device", () => {
  act(() => togglePane(ctx));
  act(() => setWidth("t1", 500));
  act(() => togglePane({ ...ctx, tabId: "t2" }));
  expect(pane("t2")?.width).toBe(500);
});

it("reopens the views last used on a host", async () => {
  const user = userEvent.setup();
  open();
  await addView(user, "Two");
  act(() => togglePane({ ...ctx, tabId: "t3" }));
  expect(pane("t3")?.regions.map((r) => r.viewId)).toEqual(["test.two"]);
});
