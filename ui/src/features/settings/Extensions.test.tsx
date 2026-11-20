import { act, fireEvent, render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { answerAsk, readExtPrefs, setWhere, useExtStore } from "../../extensions/prefs";
import { defineExtension, forgetExtensions, setExtensionOn } from "../../extensions/registry";
import { TEST_EXT, host } from "../../extensions/testManifest";
import { useHosts } from "../../state/hosts";
import { useUi } from "../../state/ui";
import { Rail } from "../rail/Rail";
import { useRailPrefs } from "../rail/prefs";
import { SidePane } from "../sidepane/SidePane";
import { addView, togglePane, useSidePane } from "../sidepane/useSidePane";
import { Extensions } from "./Extensions";
import { Settings } from "./Settings";

const copied = vi.fn(async (_text: string) => {});
vi.mock("../../app/clipboard", () => ({ copyText: (t: string) => copied(t) }));

beforeEach(() => {
  localStorage.clear();
  useExtStore.setState(readExtPrefs(), true);
  useRailPrefs.setState({ collapsed: {}, order: [], hidden: {} });
  useHosts.setState({ hosts: [host()] });
  useUi.setState({ railOpen: true, cardsOpen: null, settingsFocus: null, extensionFocus: null });
  defineExtension(TEST_EXT);
});
afterEach(() => forgetExtensions());

const page = () => screen.getByRole("region", { name: "Test Ext settings" });

it("Extensions page renders declared options and Adds visibility", async () => {
  render(<Extensions />);
  const list = screen.getByRole("region", { name: "Installed extensions" });
  expect(within(list).getByRole("button", { name: /^Test Ext/ })).toHaveTextContent("Cards and a view for tests");
  expect(within(list).queryByRole("button", { name: /Install/ })).toBeNull();
  const p = page();
  expect(p).toHaveTextContent("1.0.0 · Built into Hopline");
  expect(p).toHaveTextContent("Runs true on the host over your SSH session");
  expect(within(p).getByRole("switch", { name: "Enable Test Ext" })).toHaveAttribute("aria-checked", "true");
  const every = within(p).getByRole("combobox", { name: "Refresh every" });
  expect(every).toHaveValue("60");
  expect(within(p).getByRole("checkbox", { name: "Show stopped" })).toBeChecked();
  expect(within(p).getByRole("spinbutton", { name: "Warn at disk use" })).toHaveValue(80);
  await userEvent.selectOptions(every, "15");
  expect(readExtPrefs().tx?.options).toEqual({ every: "15" });
  expect(within(p).getByRole("checkbox", { name: "Disk usage · rail card visible" })).toBeChecked();
  const pods = within(p).getByRole("checkbox", { name: "Pods · side-pane view visible" });
  await userEvent.click(pods);
  expect(readExtPrefs().tx?.views).toEqual({ "tx.pods": false });
  // No uninstall for a built-in.
  expect(screen.queryByText(/Uninstall/)).toBeNull();
});

it("Visible unchecked hides that card", async () => {
  render(
    <>
      <Rail tabId="t1" hostId="h1" />
      <Extensions />
    </>,
  );
  expect(screen.getByText("82%")).toBeInTheDocument();
  await userEvent.click(within(page()).getByRole("checkbox", { name: "Disk usage · rail card visible" }));
  expect(useRailPrefs.getState().hidden["tx.disk"]).toBe(true);
  expect(screen.queryByText("82%")).toBeNull();
});

it("turning it off removes its card from an open rail at once and tags the row Off", async () => {
  render(
    <>
      <Rail tabId="t1" hostId="h1" />
      <Extensions />
    </>,
  );
  await userEvent.click(within(page()).getByRole("switch", { name: "Enable Test Ext" }));
  expect(screen.queryByText("82%")).toBeNull();
  const list = screen.getByRole("region", { name: "Installed extensions" });
  expect(within(list).getByText("Off")).toBeInTheDocument();
  // The row's ⋯ turns it back on.
  await userEvent.click(within(list).getByRole("button", { name: "More for Test Ext" }));
  await userEvent.click(await screen.findByRole("menuitem", { name: "Turn on" }));
  expect(screen.getByText("82%")).toBeInTheDocument();
});

it("Report a problem copies a plain-text report and says so", async () => {
  render(<Extensions />);
  await userEvent.click(within(page()).getByRole("button", { name: "More for Test Ext" }));
  await userEvent.click(await screen.findByRole("menuitem", { name: "Report a problem…" }));
  expect(copied).toHaveBeenCalledOnce();
  const text = copied.mock.calls[0]?.[0] ?? "";
  expect(text).toContain("Extension: Test Ext 1.0.0 (built in)");
  expect(text).toContain(`Hopline: ${APP_VERSION}`);
  expect(text).toMatch(/^OS: /m);
  expect(await screen.findByRole("status")).toHaveTextContent(
    "Copied. Paste it into a new issue on Hopline's project page.",
  );
});

it("Forget N host answers clears them, and switching away from Ask keeps them until then", async () => {
  useHosts.setState({ hosts: [host(), host({ id: "h2" })] });
  setWhere("tx", { mode: "ask" });
  answerAsk("tx", "h1", false);
  answerAsk("tx", "h2", true);
  // A deleted host's answer is not counted (ui-b M7).
  answerAsk("tx", "gone", true);
  render(<Extensions />);
  await userEvent.click(within(page()).getByRole("radio", { name: "All hosts" }));
  expect(within(page()).queryByRole("button", { name: /Forget/ })).toBeNull();
  await userEvent.click(within(page()).getByRole("radio", { name: "Ask the first time on each host" }));
  expect(readExtPrefs().tx?.answers).toEqual({ h1: false, h2: true, gone: true });
  await userEvent.click(within(page()).getByRole("button", { name: "Forget 2 host answers" }));
  expect(readExtPrefs().tx?.answers).toEqual({});
  expect(within(page()).queryByRole("button", { name: /Forget/ })).toBeNull();
  expect(within(page()).getByRole("group", { name: "Where it runs" })).toBeInTheDocument();
});

it("a collapsed card in ask mode shows the prompt beside its title", async () => {
  forgetExtensions();
  defineExtension({
    ...TEST_EXT,
    railCards: [{ id: "disk", title: "Disk usage", order: 45, defaultCollapsed: true, render: () => "82%" }],
  });
  setWhere("tx", { mode: "ask" });
  render(<Rail tabId="t1" hostId="h1" />);
  await userEvent.click(screen.getByRole("button", { name: "Allow" }));
  expect(screen.queryByText("Run Test Ext on prod-db?")).toBeNull();
  expect(screen.getByText("82%")).not.toBeVisible();
});

it("a card's Extension settings… opens that extension's page", async () => {
  defineExtension({ ...TEST_EXT, id: "ax", name: "Alpha Ext", railCards: [], sideViews: [] });
  const openTool = vi.fn();
  useUi.setState({ openTool });
  render(<Rail tabId="t1" hostId="h1" />);
  await userEvent.click(screen.getByRole("button", { name: "Actions for Disk usage card" }));
  await userEvent.click(await screen.findByRole("menuitem", { name: "Extension settings…" }));
  expect(openTool).toHaveBeenCalledWith("tool:settings");
  render(<Settings />);
  // Alpha Ext sorts first, yet Test Ext's page opens.
  expect(screen.getByRole("region", { name: "Test Ext settings" })).toBeInTheDocument();
  expect(useUi.getState().extensionFocus).toBeNull();
});

it("ask shows a one-line prompt in the card and remembers the answer", async () => {
  setWhere("tx", { mode: "ask" });
  render(<Rail tabId="t1" hostId="h1" />);
  expect(screen.getByText("Run Test Ext on prod-db?")).toBeInTheDocument();
  await userEvent.click(screen.getByRole("button", { name: "Allow" }));
  expect(screen.getByText("82%")).toBeInTheDocument();
  expect(readExtPrefs().tx?.answers).toEqual({ h1: true });
});

it("where it runs: match takes tags and folders", async () => {
  render(<Extensions />);
  await userEvent.click(within(page()).getByRole("radio", { name: /Only hosts tagged/ }));
  await userEvent.type(within(page()).getByRole("textbox", { name: "Tags" }), "docker, web");
  await userEvent.type(within(page()).getByRole("textbox", { name: "Folders" }), "prod/");
  expect(readExtPrefs().tx?.where).toEqual({ mode: "match", tags: ["docker", "web"], folders: ["prod/"] });
});

it("the rail's Extensions… link opens Settings at Extensions", async () => {
  const openTool = vi.fn();
  useUi.setState({ openTool });
  render(<Rail tabId="t1" hostId="h1" />);
  await userEvent.click(screen.getByRole("button", { name: "Cards…" }));
  await userEvent.click(screen.getByRole("button", { name: "Extensions…" }));
  expect(openTool).toHaveBeenCalledWith("tool:settings");
  render(<Settings />);
  expect(screen.getByRole("button", { name: "Extensions" })).toHaveAttribute("aria-current", "page");
  act(() => useUi.setState({ settingsFocus: null }));
  expect(screen.getAllByRole("button", { name: "General" })[0]).toBeInTheDocument();
});

it("ask shows the prompt in an open view; off removes the view from the mounted pane", async () => {
  setWhere("tx", { mode: "ask" });
  useSidePane.setState({ tabs: {} });
  const ctx = { tabId: "t1", hostId: "h1", backendId: "b1", route: { Session: "b1" } };
  act(() => {
    togglePane(ctx);
    addView(ctx, "tx.pods");
  });
  render(<SidePane ctx={ctx} tabTitle="prod-db" />);
  expect(screen.getByText("Run Test Ext on prod-db?")).toBeInTheDocument();
  await userEvent.click(screen.getByRole("button", { name: "Allow" }));
  expect(screen.getByText("pods body")).toBeInTheDocument();
  act(() => setExtensionOn("tx", false));
  expect(screen.queryByText("pods body")).toBeNull();
  expect(screen.queryByText("Pods")).toBeNull();
});

it("a default-hidden card's Visible box is unticked on first run, and ticking it shows the card", async () => {
  defineExtension({
    ...TEST_EXT,
    id: "hid",
    name: "Hid Ext",
    railCards: [{ id: "late", title: "Late card", order: 46, defaultHidden: true, render: () => "body" }],
    sideViews: [],
  });
  render(
    <>
      <Rail tabId="t1" hostId="h1" />
      <Extensions />
    </>,
  );
  const inRail = () => [...document.querySelectorAll(".rcard-title")].some((t) => t.textContent === "Late card");
  expect(inRail()).toBe(false);
  await userEvent.click(screen.getByRole("button", { name: /^Hid Ext/ }));
  const box = screen.getByRole("checkbox", { name: "Late card · rail card visible" });
  expect(box).not.toBeChecked();
  await userEvent.click(box);
  expect(inRail()).toBe(true);
  expect(box).toBeChecked();
});

it("an extension row's right-click and Shift+F10 open its ⋯ menu's items (A-09)", async () => {
  render(<Extensions />);
  const list = screen.getByRole("region", { name: "Installed extensions" });
  const names = () =>
    within(screen.getByRole("menu"))
      .getAllByRole("menuitem")
      .map((i) => i.textContent);
  const pick = within(list).getByRole("button", { name: /^Test Ext/ });
  fireEvent.contextMenu(pick);
  await screen.findByRole("menu");
  expect(names()).toEqual(["Turn off", "Report a problem…"]);
  await userEvent.keyboard("{Escape}");
  pick.focus();
  await userEvent.keyboard("{Shift>}{F10}{/Shift}");
  await screen.findByRole("menu");
  expect(names()).toEqual(["Turn off", "Report a problem…"]);
});
