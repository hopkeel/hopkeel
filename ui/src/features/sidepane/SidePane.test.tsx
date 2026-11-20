import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { Menu } from "@base-ui/react/menu";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { PanelBoundary } from "../../app/PanelBoundary";
import { useSessions } from "../../state/sessions";
import { SidePane } from "./SidePane";
import { CANVAS_MIN, fitWidth, setWidth, togglePane, useSidePane, type PaneState } from "./useSidePane";
import { registerSideView, unregisterSideView, type SideViewCtx } from "./views";

const ctx: SideViewCtx = { tabId: "t1", hostId: "h1", backendId: "b1", route: { Session: "b1" } };
const pane = (id = "t1"): PaneState | undefined => useSidePane.getState().tabs[id];
const IDS = ["test.one", "test.two", "test.menu", "test.boom", "test.badsub"];
let oneAvailable = true;

beforeEach(() => {
  localStorage.clear();
  useSidePane.setState({ tabs: {} });
  registerSideView({
    id: "test.one",
    title: "One",
    order: 1,
    available: () => oneAvailable,
    subtitle: () => "/srv",
    render: (c) => <p>one {String(c.maximized)}</p>,
  });
  oneAvailable = true;
  registerSideView({
    id: "test.menu",
    title: "Menu",
    order: 3,
    render: () => (
      <Menu.Root>
        <Menu.Trigger>Actions</Menu.Trigger>
        <Menu.Portal>
          <Menu.Positioner>
            <Menu.Popup>
              <Menu.Item>Do it</Menu.Item>
            </Menu.Popup>
          </Menu.Positioner>
        </Menu.Portal>
      </Menu.Root>
    ),
  });
  registerSideView({
    id: "test.boom",
    title: "Boom",
    order: 4,
    render: () => {
      throw new Error("view broke");
    },
  });
  registerSideView({ id: "test.two", title: "Two", order: 2, render: () => <p>two</p> });
});
afterEach(() => IDS.forEach(unregisterSideView));

const open = () => {
  act(() => togglePane(ctx));
  return render(<SidePane ctx={ctx} tabTitle="prod-db" />);
};
const addView = async (user: ReturnType<typeof userEvent.setup>, name: string) => {
  await user.click(screen.getByRole("button", { name: "Add view" }));
  await user.click(await screen.findByRole("menuitem", { name }));
};

it("opens with Add view and lists available views", async () => {
  const user = userEvent.setup();
  open();
  await user.click(screen.getByRole("button", { name: "Add view" }));
  expect(await screen.findByRole("menuitem", { name: "One" })).toBeTruthy();
  expect(screen.getByRole("menuitem", { name: "Two" })).toBeTruthy();
});

it("shows a disabled item when no view is available", async () => {
  IDS.forEach(unregisterSideView);
  const user = userEvent.setup();
  open();
  await user.click(screen.getByRole("button", { name: "Add view" }));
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
  await user.click(screen.getByRole("button", { name: "Maximize One" }));
  expect(pane()?.max).toBe("test.one");
  // The board's single header: tab › view, and a visible Restore with the Esc hint; no Add view.
  expect(screen.getByRole("button", { name: "Restore" })).toHaveTextContent("Restore Esc");
  expect(screen.queryByRole("button", { name: "Add view" })).toBeNull();
  // Hidden by maximize, still mounted (R-19).
  expect(screen.getByText("two").closest("[data-region]")?.hasAttribute("hidden")).toBe(true);
  // Maximize hands focus to Restore on the next animation frame; Esc only reaches the pane once it is there.
  // Waiting for it keeps the test from racing that frame (it failed when this file ran alone).
  await waitFor(() => expect(screen.getByRole("button", { name: "Restore" })).toHaveFocus());
  await user.keyboard("{Escape}");
  expect(pane()?.max).toBeNull();
});

it("Esc is ignored while a menu is open", async () => {
  const user = userEvent.setup();
  open();
  await addView(user, "Menu");
  await user.click(screen.getByRole("button", { name: "Maximize Menu" }));
  await user.click(screen.getByRole("button", { name: "Actions" }));
  await screen.findByRole("menuitem", { name: "Do it" });
  await user.keyboard("{Escape}");
  expect(pane()?.max).toBe("test.menu");
});

it("Restore button restores", async () => {
  const user = userEvent.setup();
  open();
  await addView(user, "One");
  await user.click(screen.getByRole("button", { name: "Maximize One" }));
  await user.click(screen.getByRole("button", { name: "Restore" }));
  expect(pane()?.max).toBeNull();
});

it("a maximized view that stops being available no longer maximizes the pane", async () => {
  const user = userEvent.setup();
  const { rerender } = open();
  await addView(user, "One");
  await addView(user, "Two");
  await user.click(screen.getByRole("button", { name: "Maximize One" }));
  oneAvailable = false;
  rerender(<SidePane ctx={{ ...ctx, route: null }} tabTitle="prod-db" />);
  expect(screen.queryByText(/Restore/)).toBeNull();
  expect(screen.getByRole("button", { name: "Add view" })).toBeTruthy();
  expect(screen.getByText("two").closest("[data-region]")?.hasAttribute("hidden")).toBe(false);
});

it("a view that throws shows the boundary fallback in its region only", async () => {
  vi.spyOn(console, "error").mockImplementation(() => {});
  const onCrash = vi.fn();
  const user = userEvent.setup();
  act(() => togglePane(ctx));
  render(
    <PanelBoundary onCrash={onCrash}>
      <SidePane ctx={ctx} tabTitle="prod-db" />
    </PanelBoundary>,
  );
  await addView(user, "Two");
  await addView(user, "Boom");
  expect(screen.getByRole("alert").textContent).toContain("This panel hit an error");
  expect(screen.getByText("two")).toBeTruthy();
  expect(onCrash).not.toHaveBeenCalled();
  vi.restoreAllMocks();
});

it("a region drag is measured in its own pane, not another tab's", async () => {
  const user = userEvent.setup();
  const other = { ...ctx, tabId: "t0" };
  act(() => togglePane(other));
  act(() =>
    useSidePane.setState((s) => ({
      tabs: {
        ...s.tabs,
        t0: {
          ...s.tabs.t0!,
          regions: [
            { viewId: "test.one", size: 50 },
            { viewId: "test.two", size: 50 },
          ],
        },
      },
    })),
  );
  render(
    <div hidden>
      <SidePane ctx={other} tabTitle="other" />
    </div>,
  );
  open();
  await addView(user, "One");
  await addView(user, "Two");
  const rows = document.querySelectorAll<HTMLElement>(".sp-regions");
  const mine = rows[rows.length - 1];
  if (!mine) throw new Error("no regions");
  Object.defineProperty(mine, "clientHeight", { value: 400 });
  const seps = screen.getAllByRole("separator", { name: "Resize regions" });
  const sep = seps[seps.length - 1];
  if (!sep) throw new Error("no separator");
  fireEvent.pointerDown(sep, { clientY: 100, pointerId: 1 });
  fireEvent.pointerMove(sep, { clientY: 140, pointerId: 1 });
  fireEvent.pointerUp(sep, { pointerId: 1 });
  expect(pane()?.regions.map((r) => Math.round(r.size))).toEqual([60, 40]);
});

it("region separator reports its share of the pair and clamps to 20–80", async () => {
  const user = userEvent.setup();
  open();
  await addView(user, "One");
  await addView(user, "Two");
  await addView(user, "Menu");
  const sep = screen.getAllByRole("separator", { name: "Resize regions" })[0];
  if (!sep) throw new Error("no separator");
  expect(sep.getAttribute("aria-valuenow")).toBe("50");
  for (let i = 0; i < 30; i++) fireEvent.keyDown(sep, { key: "ArrowDown" });
  expect(sep.getAttribute("aria-valuenow")).toBe("80");
  for (let i = 0; i < 30; i++) fireEvent.keyDown(sep, { key: "ArrowUp" });
  expect(sep.getAttribute("aria-valuenow")).toBe("20");
});

it("fitWidth gives way to the canvas minimum but never below 320", () => {
  expect(fitWidth(640, null)).toBe(640);
  expect(fitWidth(640, 1400)).toBe(640);
  expect(fitWidth(640, 800)).toBe(800 - CANVAS_MIN - 6);
  expect(fitWidth(640, 500)).toBe(320);
});

it("returns focus to the terminal when the last region or all views close", async () => {
  const panel = document.createElement("div");
  panel.id = "panel-t1";
  panel.innerHTML = '<textarea class="xterm-helper-textarea"></textarea>';
  document.body.append(panel);
  const user = userEvent.setup();
  open();
  await addView(user, "Two");
  await user.click(screen.getByRole("button", { name: "Close Two" }));
  expect(document.activeElement).toBe(panel.querySelector("textarea"));
  (document.activeElement as HTMLElement).blur();
  act(() => togglePane(ctx));
  await addView(user, "Two");
  await user.click(screen.getByRole("button", { name: "Close all views" }));
  expect(document.activeElement).toBe(panel.querySelector("textarea"));
  panel.remove();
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

it("persists the dragged width on pointer up, not on every move", () => {
  open();
  const sep = screen.getByRole("separator", { name: "Resize views" });
  fireEvent.pointerDown(sep, { clientX: 500, pointerId: 1 });
  fireEvent.pointerMove(sep, { clientX: 400, pointerId: 1 });
  expect(sep.getAttribute("aria-valuenow")).toBe("740");
  expect(localStorage.getItem("hopline.sidepane")).toBeNull();
  fireEvent.pointerUp(sep, { pointerId: 1 });
  expect(localStorage.getItem("hopline.sidepane")).toContain("740");
});

it("drops a tab's pane state when its session closes", () => {
  const id = useSessions.getState().open({ quick: "a@b" });
  act(() => togglePane({ ...ctx, tabId: id }));
  expect(pane(id)).toBeDefined();
  act(() => useSessions.getState().close(id));
  expect(pane(id)).toBeUndefined();
});

const frame = () => act(() => new Promise<void>((r) => requestAnimationFrame(() => r())));
const termPanel = () => {
  const panel = document.createElement("div");
  panel.id = "panel-t1";
  panel.innerHTML = '<textarea class="xterm-helper-textarea"></textarea>';
  document.body.append(panel);
  return panel;
};

it("a max that reappears after unavailability does not move focus", async () => {
  const panel = termPanel();
  const user = userEvent.setup();
  const { rerender } = open();
  await addView(user, "One");
  await user.click(screen.getByRole("button", { name: "Maximize One" }));
  await frame();
  expect(document.activeElement).toBe(screen.getByRole("button", { name: "Restore" }));
  oneAvailable = false;
  rerender(<SidePane ctx={{ ...ctx }} tabTitle="prod-db" />);
  panel.querySelector("textarea")?.focus();
  oneAvailable = true;
  rerender(<SidePane ctx={{ ...ctx }} tabTitle="prod-db" />);
  await frame();
  expect(screen.getByRole("button", { name: "Restore" })).toBeTruthy();
  expect(document.activeElement).toBe(panel.querySelector("textarea"));
  panel.remove();
});

it("Esc on Restore hands focus back to the region's Maximize button", async () => {
  const user = userEvent.setup();
  open();
  await addView(user, "One");
  await user.click(screen.getByRole("button", { name: "Maximize One" }));
  await frame();
  await user.keyboard("{Escape}");
  await frame();
  expect(pane()?.max).toBeNull();
  expect(document.activeElement).toBe(screen.getByRole("button", { name: "Maximize One" }));
});

it("a cancelled drag still persists the width", () => {
  open();
  const sep = screen.getByRole("separator", { name: "Resize views" });
  fireEvent.pointerDown(sep, { clientX: 500, pointerId: 1 });
  fireEvent.pointerMove(sep, { clientX: 400, pointerId: 1 });
  fireEvent.pointerCancel(sep, { pointerId: 1 });
  expect(localStorage.getItem("hopline.sidepane")).toContain("740");
});

it("re-measures room when the canvas width changes (rail toggled)", () => {
  let notify: () => void = () => {};
  const watched: Element[] = [];
  vi.stubGlobal(
    "ResizeObserver",
    class {
      constructor(cb: () => void) {
        notify = cb;
      }
      observe(el: Element) {
        watched.push(el);
      }
      disconnect() {}
    },
  );
  act(() => togglePane(ctx));
  const { container } = render(
    <div className="tv-wrap">
      <div className="panes" />
      <SidePane ctx={ctx} tabTitle="prod-db" />
    </div>,
  );
  const canvas = container.querySelector<HTMLElement>(".panes");
  const sec = container.querySelector<HTMLElement>("section.sp");
  if (!canvas || !sec) throw new Error("no layout");
  expect(watched).toContain(canvas);
  expect(watched).toContain(sec);
  Object.defineProperty(canvas, "offsetWidth", { value: 100, configurable: true });
  Object.defineProperty(sec, "offsetWidth", { value: 640, configurable: true });
  act(() => notify());
  // Room 100 + 640 = 740, so the pane yields to the 240px canvas minimum (+6 separator): 740 - 246.
  expect(screen.getByRole("separator", { name: "Resize views" }).getAttribute("aria-valuenow")).toBe("494");
  vi.unstubAllGlobals();
});

it("a subtitle component that throws leaves an empty subtitle; the view, pane and tab keep working", () => {
  vi.spyOn(console, "error").mockImplementation(() => {}); // React logs the caught error
  const Bad = () => {
    throw new Error("subtitle broke");
  };
  registerSideView({
    id: "test.badsub",
    title: "Bad",
    order: 5,
    subtitle: () => <Bad />,
    render: () => <p>bad body</p>,
  });
  const crashed = vi.fn();
  act(() => togglePane(ctx));
  act(() => useSidePane.setState({ tabs: { t1: { ...pane()!, regions: [{ viewId: "test.badsub", size: 100 }] } } }));
  render(
    <PanelBoundary onCrash={crashed}>
      <SidePane ctx={ctx} tabTitle="prod-db" />
    </PanelBoundary>,
  );
  expect(screen.getByText("bad body")).toBeInTheDocument();
  expect(document.querySelector(".sp-rsub")).toBeEmptyDOMElement();
  expect(screen.queryByText("This panel hit an error.")).toBeNull();
  expect(crashed).not.toHaveBeenCalled();
  vi.restoreAllMocks();
});

it("eases open once: the opening mark goes when its own animation ends, not a child's", () => {
  open();
  const views = screen.getByRole("region", { name: "Views" });
  expect(views).toHaveAttribute("data-opening");
  const end = (el: Element) => act(() => void el.dispatchEvent(new Event("animationend", { bubbles: true })));
  end(views.firstElementChild as Element); // a child's animation bubbles up: ignored
  expect(views).toHaveAttribute("data-opening");
  end(views);
  expect(views).not.toHaveAttribute("data-opening");
});
