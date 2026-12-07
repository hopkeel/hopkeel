import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, expect, it, vi } from "vitest";

const lock = vi.fn(async () => null),
  appStatus = vi.fn(async () => "Unlocked");
vi.mock("../../bindings", () => ({
  MENU_SETTINGS_EVENT: "menu-settings",
  commands: {
    localInfo: async () => ({ os: null, shell: "/bin/sh", home: "/home/me" }),
    lock: () => lock(),
    appStatus: () => appStatus(),
    listBackups: async () => [],
    unlock: vi.fn(),
  },
}));
vi.mock("../../features/vaults/SyncHost", () => ({ SyncHost: () => null }));
vi.mock("../../features/remote/RemoteHost", () => ({ RemoteHost: () => null }));
vi.mock("../prompts/PromptHost", () => ({ PromptHost: () => null }));
vi.mock("../tunnels/TunnelHost", () => ({ TunnelHost: () => null }));
vi.mock("../hosts/HostsTab", () => ({ HostsTab: () => <div>hosts-stub</div> }));
vi.mock("../hosts/Keychain", () => ({ Keychain: () => null }));
vi.mock("../terminal/TerminalView", () => ({ TerminalView: () => null }));
import { App } from "../../app/App";
import { useHosts } from "../../state/hosts";
import { useSessions } from "../../state/sessions";

const host = {
  id: "h1",
  label: "db-1",
  folder: ["prod"],
  hostname: "10.0.0.1",
  port: 22,
  tags: [],
  chain_labels: [],
  chain_ids: [],
  vault_id: "v",
  totp: false,
  startup_snippet: null,
  username: null,
  identity: null,
  auth: null,
  terminal: null,
};
beforeEach(() => {
  lock.mockClear();
  useSessions.setState({ sessions: {} });
  useHosts.setState({ hosts: [host], vaults: [], navVault: null });
});

async function openPalette() {
  render(<App />);
  await screen.findByText("hosts-stub");
  await userEvent.keyboard("{Control>}k{/Control}");
  return screen.findByRole("combobox");
}

it("palette offers quick connect for user@host:port first", async () => {
  const input = await openPalette();
  await userEvent.type(input, "root@10.1.2.3:2222");
  const opts = screen.getAllByRole("option");
  expect(opts[0]).toHaveTextContent("Quick connect to root@10.1.2.3:2222");
});

it("bare unknown hostname offers quick connect first", async () => {
  const input = await openPalette();
  await userEvent.type(input, "build.example.com");
  expect(screen.getAllByRole("option")[0]).toHaveTextContent("Quick connect to build.example.com");
});

it("palette Enter on host result opens session", async () => {
  const input = await openPalette();
  await userEvent.type(input, "db");
  expect(screen.getAllByRole("option")[0]).toHaveTextContent("Connect: prod/db-1");
  await userEvent.keyboard("{Enter}");
  expect(Object.values(useSessions.getState().sessions)[0]?.hostId).toBe("h1");
  await waitFor(() => expect(screen.queryByRole("combobox")).toBeNull());
});

it("palette Lock vault calls lock and returns to unlock screen", async () => {
  const input = await openPalette();
  await userEvent.type(input, "lock");
  await userEvent.keyboard("{Enter}");
  expect(await screen.findByRole("button", { name: /unlock/i })).toBeInTheDocument();
  expect(lock).toHaveBeenCalled();
  expect(useHosts.getState().hosts).toEqual([]);
});

it("Ctrl/Cmd+K opens palette and Escape restores focus", async () => {
  render(<App />);
  await screen.findByText("hosts-stub");
  const btn = screen.getByRole("button", { name: "Search or connect" });
  btn.focus();
  await userEvent.keyboard("{Control>}k{/Control}");
  expect(await screen.findByRole("combobox")).toHaveFocus();
  await userEvent.keyboard("{Escape}");
  await waitFor(() => expect(screen.queryByRole("combobox")).toBeNull());
  await waitFor(() => expect(btn).toHaveFocus());
});

it("scrolls the active option into view", async () => {
  const scroll = vi.fn();
  Element.prototype.scrollIntoView = scroll;
  const input = await openPalette();
  await userEvent.type(input, "e");
  scroll.mockClear();
  await userEvent.keyboard("{ArrowDown}");
  expect(scroll).toHaveBeenCalledWith({ block: "nearest" });
});

it("Ctrl+K does nothing while another dialog is open", async () => {
  render(<App />);
  await screen.findByText("hosts-stub");
  const d = document.createElement("div");
  d.setAttribute("role", "dialog");
  d.setAttribute("data-open", "");
  document.body.append(d);
  await userEvent.keyboard("{Control>}k{/Control}");
  expect(screen.queryByRole("combobox")).toBeNull();
  d.remove();
});

it("Ctrl+K inside the terminal goes to the shell but Ctrl+Shift+K opens the palette", async () => {
  render(<App />);
  await screen.findByText("hosts-stub");
  const term = document.createElement("div");
  term.className = "xterm";
  term.tabIndex = 0;
  document.body.append(term);
  term.focus();
  await userEvent.keyboard("{Control>}k{/Control}");
  expect(screen.queryByRole("combobox")).toBeNull();
  await userEvent.keyboard("{Control>}{Shift>}k{/Shift}{/Control}");
  expect(await screen.findByRole("combobox")).toBeInTheDocument();
  term.remove();
});

it("quick connect matches the backend parser", async () => {
  const input = await openPalette();
  const first = () => screen.getAllByRole("option")[0]?.textContent;
  fireEvent.change(input, { target: { value: "root@[::1]:22" } });
  expect(first()).toContain("Quick connect to root@[::1]:22");
  for (const bad of ["root@h:0", "root@h:99999", "a@b@c"]) {
    await userEvent.clear(input);
    await userEvent.type(input, bad);
    expect(screen.queryByText(/Quick connect to/)).toBeNull();
  }
});

it("Enter during IME composition does not run", async () => {
  const input = await openPalette();
  await userEvent.type(input, "root@h");
  fireEvent.keyDown(input, { key: "Enter", isComposing: true });
  expect(Object.keys(useSessions.getState().sessions)).toHaveLength(0);
});

it("opens at the title-bar pill: whole-pixel place under it and the pill's rect to grow from; reduced motion fades", async () => {
  const rect = { left: 960, top: 6, width: 250, height: 28, right: 1210, bottom: 34, x: 960, y: 6 };
  const spy = vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockImplementation(function (this: HTMLElement) {
    return {
      ...(this.classList.contains("cmd-pill") ? rect : { left: 0, top: 0, width: 0, height: 0 }),
      toJSON: () => ({}),
    } as DOMRect; // only the fields placePalette reads
  });
  vi.stubGlobal("innerWidth", 1400);
  await openPalette();
  const box = screen.getByRole("dialog", { name: "Command palette" });
  expect(box.style).toMatchObject({ left: "805px", top: "40px", width: "560px" });
  expect(box.style.getPropertyValue("--pal-dx")).toBe("155px");
  expect(box.style.getPropertyValue("--pal-dy")).toBe("-34px");
  expect(box.style.getPropertyValue("--pal-pw")).toBe("250px");
  await userEvent.keyboard("{Escape}");
  await waitFor(() => expect(screen.queryByRole("dialog", { name: "Command palette" })).toBeNull());
  // Reduced motion: the same place, nothing to grow from.
  vi.stubGlobal("matchMedia", (q: string) => ({
    matches: q.includes("reduce"),
    addEventListener: () => {},
    removeEventListener: () => {},
  }));
  await userEvent.keyboard("{Control>}k{/Control}");
  const again = await screen.findByRole("dialog", { name: "Command palette" });
  expect(again.style.left).toBe("805px");
  expect(again.style.getPropertyValue("--pal-dx")).toBe("");
  spy.mockRestore();
  vi.unstubAllGlobals();
});

it("ctrl_k_open_vault_first_others_collapsed", async () => {
  const at = (id: string, label: string, vault_id: string) => ({ ...host, id, label, folder: [], vault_id });
  useHosts.setState({
    vault: { id: "p", name: "Personal" },
    vaults: [
      { id: "p", name: "Personal", role: "owner" },
      { id: "t1", name: "ARIA Team Vault", role: "admin" },
      { id: "t2", name: "Infra Team", role: "member" },
    ].map((v) => ({ ...v, state: { type: "UpToDate" }, attention: null, joining: null, ready_to_send: 0 })) as never,
    navVault: "t1",
    hosts: [at("a1", "aria-utility", "t1"), at("b1", "utility-backup", "p"), at("c1", "infra-utility", "t2")],
  });
  const input = await openPalette();
  await userEvent.type(input, "utility");
  const labels = () => screen.getAllByRole("option").map((o) => o.textContent);
  expect(labels()).toContain("Connect: aria-utility");
  expect(labels().join("|")).not.toMatch(/utility-backup|infra-utility/);
  expect(screen.queryByRole("group", { name: "Infra Team" })).toBeNull();
  const more = screen.getByRole("option", { name: "Also in other vaults: 2 matches, select to show" });
  // The muted line expands in place (the palette stays open), and its name says so.
  await userEvent.click(more);
  expect(screen.getByRole("option", { name: "Also in other vaults: 2 matches, shown below" })).toBeInTheDocument();
  const infra = screen.getByRole("group", { name: "Infra Team" });
  expect(screen.getByRole("group", { name: "Personal" })).toHaveTextContent("Connect: utility-backup");
  await userEvent.click(screen.getByRole("option", { name: /Connect: infra-utility/ }));
  expect(infra).toHaveTextContent("Opens in Infra Team");
  expect(useHosts.getState().navVault).toBe("t2");
  expect(Object.values(useSessions.getState().sessions).map((s) => s.hostId)).toEqual(["c1"]);
});

it("the other vaults' count is the real one, and two vaults with one name stay apart (owner R2 F11)", async () => {
  const at = (id: string, label: string, vault_id: string) => ({ ...host, id, label, folder: [], vault_id });
  const look = { state: { type: "UpToDate" }, attention: null, joining: null, ready_to_send: 0 };
  useHosts.setState({
    vault: { id: "p", name: "Personal" },
    vaults: [
      { id: "p", name: "Personal", role: "owner", ...look },
      { id: "t1", name: "Infra", role: "admin", ...look },
      { id: "t2", name: "Infra", role: "member", ...look },
    ] as never,
    navVault: null,
    hosts: [...Array.from({ length: 60 }, (_, i) => at(`a${i}`, `edge-${i}`, "t1")), at("b1", "edge", "t2")],
  });
  const input = await openPalette();
  await userEvent.type(input, "edge");
  await userEvent.click(screen.getByRole("option", { name: /^Also in other vaults: 61 matches/ }));
  expect(screen.getAllByRole("group", { name: "Infra" })).toHaveLength(2);
});

it("a pick while the palette is closing does nothing: one Enter connects once, a second Enter or click is ignored", async () => {
  const input = await openPalette();
  await userEvent.type(input, "db-1");
  // Hold the close mid-way, as a real 120 ms shrink does: Base UI waits for this animation before unmounting.
  const hold = { finished: new Promise(() => {}), effect: { getTiming: () => ({ duration: 120, iterations: 1 }) } };
  // jsdom has no Web Animations; give popups this one (only the fields Base UI reads).
  Object.defineProperty(Element.prototype, "getAnimations", { configurable: true, value: () => [hold] });
  await userEvent.keyboard("{Enter}");
  expect(Object.keys(useSessions.getState().sessions)).toHaveLength(1);
  const box = screen.getByRole("dialog", { hidden: true });
  expect(box).toHaveAttribute("data-ending-style");
  await userEvent.keyboard("{Enter}");
  fireEvent.click(screen.getAllByRole("option", { hidden: true })[0] as HTMLElement);
  expect(Object.keys(useSessions.getState().sessions)).toHaveLength(1);
  Reflect.deleteProperty(Element.prototype, "getAnimations");
});
