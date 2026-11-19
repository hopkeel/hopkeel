import { act, render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { readExtPrefs, setWhere, useExtStore } from "../../extensions/prefs";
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

const reportProblem = vi.fn(async () => ({ status: "ok" as const, data: null }));
vi.mock("../../bindings", async (orig) => ({
  ...(await orig<Record<string, unknown>>()),
  commands: { reportProblem: () => reportProblem() },
}));

beforeEach(() => {
  localStorage.clear();
  useExtStore.setState(readExtPrefs(), true);
  useRailPrefs.setState({ collapsed: {}, order: [], hidden: {} });
  useHosts.setState({ hosts: [host()] });
  useUi.setState({ railOpen: true, cardsOpen: null, settingsFocus: null });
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
  expect(readExtPrefs().tx?.hidden).toEqual(["tx.pods"]);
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

it("Report a problem opens the issue page", async () => {
  render(<Extensions />);
  await userEvent.click(within(page()).getByRole("button", { name: "More for Test Ext" }));
  await userEvent.click(await screen.findByRole("menuitem", { name: "Report a problem…" }));
  expect(reportProblem).toHaveBeenCalledOnce();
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
