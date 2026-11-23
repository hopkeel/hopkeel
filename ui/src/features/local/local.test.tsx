import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, expect, it, vi } from "vitest";
import type { HostSummary, LocalInfo } from "../../bindings";
import { Tabs } from "../../app/Tabs";
import { useSessions, type Session } from "../../state/sessions";
import { useSettings } from "../../state/tabs";
import { useUi } from "../../state/ui";
import { ConnectLayer } from "../connect/ConnectLayer";
import { HostTable } from "../hosts/HostTable";
import { listCommands } from "../palette/commands";
import { Rail } from "../rail/Rail";
import { useRailPrefs } from "../rail/prefs";
import { loadLocalInfo, useLocalInfo } from "./local";

const INFO: LocalInfo = {
  os: { id: "ubuntu", id_like: ["debian"], pretty: "Ubuntu 24.04 LTS", kernel: "Linux 6.8.0", arch: "x86_64" },
  shell: "/bin/bash",
  home: "/home/ana",
};
const localInfo = vi.fn(async () => INFO);
vi.mock("../../bindings", () => ({ commands: { localInfo: () => localInfo(), lock: async () => {} } }));

const h = (id: string): HostSummary => ({
  id,
  label: id,
  folder: [],
  hostname: `${id}.example`,
  port: 22,
  tags: [],
  chain_labels: [],
  chain_ids: [],
  vault_id: "v",
  totp: false,
  startup_snippet: null,
  unverified_change: null,
  unverified_waiting: 0,
  holds_secrets: false,
  username: null,
  identity: null,
  auth: null,
  terminal: null,
});
const noop = () => {};
const table = (view: "list" | "grid" = "list") => (
  <HostTable
    hosts={[h("a"), h("b")]}
    view={view}
    local
    connected={new Set()}
    onOpen={noop}
    onEdit={noop}
    onDuplicate={noop}
    onDelete={noop}
    onAddTag={noop}
    onExport={noop}
  />
);
const sessions = () => Object.entries(useSessions.getState().sessions);
const localRow = () => screen.getByRole("row", { name: "This device, local" });

beforeEach(() => {
  useSessions.setState({ sessions: {} });
  useLocalInfo.setState({ info: INFO });
  useUi.setState({ active: "hosts", railOpen: true, settingsFocus: null });
  useRailPrefs.setState({ collapsed: {}, order: [], hidden: {} });
});

it("This device is the first row in both views, with its OS, route local and no vault actions", async () => {
  for (const view of ["list", "grid"] as const) {
    const { unmount } = render(table(view));
    const rows = screen.getAllByRole("row").filter((r) => r.getAttribute("aria-label"));
    expect(rows[0]).toBe(localRow());
    expect(within(localRow()).getByText("local")).toBeInTheDocument();
    expect(within(localRow()).getByRole("img", { name: "Ubuntu 24.04 LTS" })).toBeInTheDocument();
    // Not selectable, not draggable: it is not in the vault.
    expect(within(localRow()).queryByRole("checkbox")).toBeNull();
    expect(localRow()).not.toHaveAttribute("draggable");
    if (view === "list") expect(within(localRow()).getByText("Ubuntu 24.04 LTS")).toBeInTheDocument();
    await userEvent.click(within(localRow()).getByRole("button", { name: "Actions for This device" }));
    const items = (await screen.findAllByRole("menuitem")).map((m) => m.textContent);
    expect(items).toEqual(["OpenEnter", "Open in new tab", "Local terminal settings…"]);
    await userEvent.keyboard("{Escape}");
    await waitFor(() => expect(screen.queryByRole("menu")).toBeNull());
    unmount();
  }
});

it("click and Enter open it (reusing its tab); Open in new tab adds one; settings opens Settings › Local terminal", async () => {
  const openTool = vi.fn();
  useUi.setState({ openTool });
  render(table());
  fireEvent.click(within(localRow()).getByText("This device"));
  expect(sessions()).toHaveLength(1);
  const [id, s] = sessions()[0] ?? [];
  expect(s?.target).toEqual({ hostId: null, quick: null, local: true });
  expect(s?.title).toBe("This device");
  expect(useUi.getState().active).toBe(id);
  localRow().focus();
  await userEvent.keyboard("{Enter}");
  expect(sessions()).toHaveLength(1);
  // An ended local tab starts again when opened.
  act(() => useSessions.getState().applyEvent(id ?? "", { type: "Closed", data: null }));
  await userEvent.keyboard("{Enter}");
  expect(useSessions.getState().sessions[id ?? ""]?.state).toBe("connecting");
  await userEvent.click(within(localRow()).getByRole("button", { name: "Actions for This device" }));
  await userEvent.click(await screen.findByRole("menuitem", { name: "Open in new tab" }));
  expect(sessions()).toHaveLength(2);
  await userEvent.click(within(localRow()).getByRole("button", { name: "Actions for This device" }));
  await userEvent.click(await screen.findByRole("menuitem", { name: "Local terminal settings…" }));
  expect(openTool).toHaveBeenCalledWith("tool:settings");
  expect(useUi.getState().settingsFocus).toBe("local");
  expect(sessions()).toHaveLength(2);
});

it("arrow keys move between This device and the host rows", async () => {
  render(table());
  localRow().focus();
  await userEvent.keyboard("{ArrowDown}");
  expect(screen.getByRole("row", { name: /^a,/ })).toHaveFocus();
  await userEvent.keyboard("{ArrowUp}");
  expect(localRow()).toHaveFocus();
  await userEvent.keyboard("{End}");
  expect(screen.getByRole("row", { name: /^b,/ })).toHaveFocus();
  await userEvent.keyboard("{Home}");
  expect(localRow()).toHaveFocus();
});

it("the palette's Open local terminal opens it", async () => {
  const cmd = listCommands().find((c) => c.title === "Open local terminal");
  await act(async () => void (await cmd?.run()));
  expect(sessions().map(([, s]) => s.target.local)).toEqual([true]);
});

it("local info is fetched once, and again on the next visit after a failure", async () => {
  useLocalInfo.setState({ info: null });
  localInfo.mockClear();
  localInfo.mockRejectedValueOnce(new Error("boom"));
  const first = render(table());
  await waitFor(() => expect(localInfo).toHaveBeenCalledTimes(1));
  await act(async () => {});
  expect(useLocalInfo.getState().info).toBeNull();
  first.unmount();
  render(table());
  await waitFor(() => expect(useLocalInfo.getState().info).toEqual(INFO));
  loadLocalInfo();
  loadLocalInfo();
  expect(localInfo).toHaveBeenCalledTimes(2);
});

it("This device is never selected, and Shift+Up onto it selects no host", async () => {
  render(table());
  expect(localRow()).toHaveAttribute("aria-selected", "false");
  const a = screen.getByRole("row", { name: /^a,/ });
  a.focus();
  await userEvent.keyboard("{Shift>}{ArrowUp}{/Shift}");
  expect(localRow()).toHaveFocus();
  expect(a).toHaveAttribute("aria-selected", "false");
  expect(screen.queryByRole("toolbar", { name: /selection/i })).toBeNull();
});

it("an empty listing still says so under This device", () => {
  render(
    <HostTable
      hosts={[]}
      view="list"
      local
      connected={new Set()}
      onOpen={noop}
      onEdit={noop}
      onDuplicate={noop}
      onDelete={noop}
      onAddTag={noop}
      onExport={noop}
    />,
  );
  expect(localRow()).toBeInTheDocument();
  expect(screen.getByText("No hosts here.")).toBeInTheDocument();
});

const openLocal = (patch: Partial<Session> = {}) => {
  const id = useSessions.getState().open({ local: true });
  // why: `open` just created this id, so the spread is a whole Session.
  useSessions.setState((st) => ({ sessions: { ...st.sessions, [id]: { ...st.sessions[id], ...patch } as Session } }));
  return useSessions.getState().sessions[id] as Session;
};

it("the rail of a local tab shows OS, Kernel, Shell and Start folder, and no SSH cards", () => {
  useSettings.setState({ local: { shell: "", args: [], cwd: "/srv" } });
  const s = openLocal({ state: "up" });
  render(<Rail tabId="t" hostId={null} session={s} />);
  const titles = screen.getAllByRole("heading", { level: 3 }).map((x) => x.querySelector(".rcard-title")?.textContent);
  expect(titles).toEqual(["Host", "Session"]);
  const rows = [
    ["OS", "Ubuntu 24.04 LTS"],
    ["Kernel", "Linux 6.8.0 · x86_64"],
    ["Shell", "/bin/bash"],
    ["Start folder", "/srv"],
  ] as const;
  for (const [k, v] of rows) expect(screen.getByText(k).nextElementSibling).toHaveTextContent(v);
});

it("a starting local tab has no route overlay, only a status for screen readers", () => {
  const s = openLocal();
  const { container } = render(<ConnectLayer id="t" s={s} />);
  expect(container.querySelector(".co")).toBeNull();
  expect(screen.getByRole("status")).toHaveTextContent("Starting shell");
});

it("a local tab carries this device's OS glyph and its status", () => {
  const s = openLocal({ state: "up" });
  render(<Tabs active="hosts" onSelect={noop} onClose={noop} />);
  expect(screen.getByRole("tab", { name: `${s.title}, Ubuntu 24.04 LTS, connected` })).toBeInTheDocument();
});
