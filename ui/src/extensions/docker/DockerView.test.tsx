import { fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { act } from "react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { defineExtension, forgetExtensions } from "../registry";
import { readExtPrefs, setOption, setWhere, useExtStore } from "../prefs";
import { useHosts } from "../../state/hosts";
import { useSessions } from "../../state/sessions";
import { useUi } from "../../state/ui";
import { listSideViews, registerSideView, unregisterSideView } from "../../features/sidepane/views";
import { addView, setMax, togglePane } from "../../features/sidepane/useSidePane";
import { Rail } from "../../features/rail/Rail";
import { setHidden, useRailPrefs } from "../../features/rail/prefs";
import { host } from "../testManifest";
import df from "./fixtures/df.txt?raw";
import dfv from "./fixtures/dfv.txt?raw";
import inspect from "./fixtures/inspect.txt?raw";
import images from "./fixtures/images.txt?raw";
import ps from "./fixtures/ps.txt?raw";
import stats from "./fixtures/stats.txt?raw";
import { refreshDocker, resetDocker } from "./useDocker";
import { DOCKER } from "./index";

const exec = vi.hoisted(() => vi.fn());
vi.mock("../../bindings", async (orig: () => Promise<Record<string, unknown>>) => ({
  ...(await orig()),
  commands: { extExec: exec },
}));

const out = (stdout: string, exit: number | null = 0) => ({ stdout, exit, truncated: false, warning: null });
const READS: Record<string, string> = {
  ps,
  stats,
  system_df: df,
  df_verbose: dfv,
  inspect,
  images,
  logs: "line one\n",
};
const answer = (_r: unknown, _e: string, command: string) => Promise.resolve(out(READS[command] ?? ""));
/** The calls of one row, as [command, args]. */
const calls = (command: string) => exec.mock.calls.filter((c) => c[2] === command).map((c) => c[3] as string[]);

beforeEach(() => {
  vi.useFakeTimers({ shouldAdvanceTime: true });
  resetDocker();
  exec.mockReset().mockImplementation(answer);
  localStorage.clear();
  useExtStore.setState(readExtPrefs(), true);
  useSessions.setState({ sessions: {} });
  useHosts.setState({ hosts: [host()] });
  useUi.setState({ active: "s1" });
  const id = useSessions.getState().open({ hostId: "h1" }, undefined, "s1");
  useSessions.setState((s) => ({
    sessions: { ...s.sessions, [id]: { ...s.sessions[id]!, tab: "s1", state: "up", backendId: "b1" } },
  }));
  useUi.setState({ active: "s1" });
  defineExtension(DOCKER);
});
afterEach(() => {
  READS.images = images;
  forgetExtensions();
  vi.useRealTimers();
});

const view = (maximized = false) => {
  const v = listSideViews().find((x) => x.id === "docker.containers");
  const ctx = { tabId: "s1", hostId: "h1", backendId: "b1", route: { Session: "b1" }, maximized };
  return render(<>{v?.render(ctx)}</>);
};
const group = (name: string) => screen.getByRole("button", { name: new RegExp(`^${name}`), expanded: true });

it("groups by compose project and Standalone", async () => {
  view();
  await screen.findByText("app-api-1");
  const names = screen.getAllByRole("button", { expanded: true }).map((b) => b.textContent);
  expect(names[0]).toMatch(/^app.*2\/3 running$/);
  expect(names[1]).toMatch(/^monitoring.*1\/1 running$/);
  expect(names[2]).toMatch(/^Standalone.*1\/1 running$/);
  expect(exec).toHaveBeenCalledWith({ Session: "b1" }, "docker", "ps", ["docker"]);
});

it("unhealthy makes count amber", async () => {
  view();
  await screen.findByText("app-api-1");
  expect(within(group("monitoring")).getByText("1/1 running")).toHaveClass("warn-text");
  expect(within(group("app")).getByText("2/3 running")).not.toHaveClass("warn-text");
});

it("env shows names only, values masked, with no way to reveal them (P55)", async () => {
  view(true);
  await userEvent.click(await screen.findByRole("button", { name: /app-worker-1/ }));
  await userEvent.click(await screen.findByRole("tab", { name: "Environment" }));
  await screen.findByText("DATABASE_URL");
  expect(screen.queryByRole("button", { name: /Reveal/ })).toBeNull();
  await userEvent.click(screen.getByRole("tab", { name: "Inspect" }));
  expect(screen.getByText(/"Env"/)).toBeInTheDocument();
});

it("Compose up asks for confirmation (ui-b M4)", async () => {
  view(true);
  await screen.findByText("app-api-1");
  await userEvent.click(screen.getByRole("button", { name: "Compose up app" }));
  const dlg = await screen.findByRole("dialog");
  expect(calls("compose_action")).toEqual([]);
  await userEvent.click(within(dlg).getByRole("button", { name: "Up" }));
  await waitFor(() => expect(calls("compose_action")).toEqual([["docker", "app", "/srv/app/compose.yaml", "up -d"]]));
});

it("logs are shown with terminal escapes dropped and control characters escaped (ui-b I3)", async () => {
  READS.logs = "\u001b[32mINFO\u001b[0m ready\u0007\n";
  view(true);
  await userEvent.click(await screen.findByRole("button", { name: /app-worker-1/ }));
  await userEvent.click(await screen.findByRole("tab", { name: "Logs" }));
  expect(await screen.findByText(/INFO ready\\x07/)).toBeInTheDocument();
  READS.logs = "line one\n";
});

it("prune preview lists items before run", async () => {
  view(true);
  await userEvent.click(await screen.findByRole("button", { name: "Clean up" }));
  await userEvent.click(await screen.findByRole("menuitem", { name: /Remove unused images/ }));
  const dlg = await screen.findByRole("dialog");
  expect(await within(dlg).findByText("ghcr.io/acme/api:1.41.0")).toBeInTheDocument();
  expect(within(dlg).getByText("sha256:0b0b")).toBeInTheDocument();
  expect(calls("prune")).toEqual([]);
  await userEvent.click(within(dlg).getByRole("button", { name: "Remove 2 images" }));
  await waitFor(() => expect(calls("prune")).toEqual([["docker", "image prune -a -f"]]));
});

it("Down asks for confirmation", async () => {
  view(true);
  await screen.findByText("app-api-1");
  await userEvent.click(screen.getByRole("button", { name: "More actions for app" }));
  await userEvent.click(await screen.findByRole("menuitem", { name: /Down/ }));
  const dlg = await screen.findByRole("dialog");
  expect(dlg).toHaveTextContent("app");
  expect(calls("compose_action")).toEqual([]);
  await userEvent.click(within(dlg).getByRole("button", { name: "Down" }));
  await waitFor(() => expect(calls("compose_action")).toEqual([["docker", "app", "/srv/app/compose.yaml", "down"]]));
});

it("exit 127 shows Docker isn't installed", async () => {
  exec.mockResolvedValue(out("", 127));
  view();
  expect(await screen.findByText("Docker isn't installed")).toBeInTheDocument();
  expect(calls("stats")).toEqual([]);
});

it("a project with several compose files has no project actions", async () => {
  view(true);
  await screen.findByText("app-api-1");
  expect(screen.getByRole("button", { name: "Compose up monitoring" })).toBeDisabled();
  expect(screen.getByRole("button", { name: "Compose up app" })).toBeEnabled();
  expect(screen.getByRole("button", { name: "Restart project app" })).toHaveTextContent("Restart");
});

it("restart runs on the container id; open shell opens a tab with the exec as its first input", async () => {
  act(() => setOption("docker", "cmd", "sudo -n docker"));
  view();
  await userEvent.click(await screen.findByRole("button", { name: /app-worker-1/ }));
  const restart = await screen.findByRole("button", { name: "Restart app-worker-1" });
  // P77: text, not the circular arrow (that is the Logs tab's Refresh on this card).
  expect(restart).toHaveTextContent("Restart");
  await userEvent.click(restart);
  await waitFor(() => expect(calls("container_action")).toEqual([["sudo -n docker", "restart", "a71e09c4d2f8"]]));
  await userEvent.click(screen.getByRole("button", { name: "Open shell in app-worker-1" }));
  const opened = Object.values(useSessions.getState().sessions).find((s) => s.title === "app-worker-1");
  expect(opened?.initialInput).toBe("sudo -n docker exec -it 'a71e09c4d2f8' sh\n");
  expect(opened?.target.hostId).toBe("h1");
});

it("stopped containers hidden when the option is off", async () => {
  act(() => setOption("docker", "stopped", false));
  view();
  await screen.findByText("app-api-1");
  expect(screen.queryByText("app-migrate-1")).toBeNull();
});

it("no poll while the tab is hidden; a stale poll never overwrites a newer one", async () => {
  useUi.setState({ active: "other" });
  view();
  await act(() => vi.advanceTimersByTimeAsync(65_000));
  expect(calls("ps")).toEqual([]);
  let first: (v: unknown) => void = () => {};
  exec.mockImplementationOnce(() => new Promise((r) => (first = r)));
  act(() => useUi.setState({ active: "s1" }));
  await waitFor(() => expect(calls("ps")).toHaveLength(1));
  // A timed tick skips while that poll is in flight; Refresh now (forced) still starts a newer one.
  await act(() => vi.advanceTimersByTimeAsync(31_000));
  expect(calls("ps")).toHaveLength(1);
  act(() => refreshDocker("b1", "docker"));
  expect(await screen.findByText("app-api-1")).toBeInTheDocument();
  first(out(ps.replace(/app-api-1/g, "stale-api-1")));
  await act(() => vi.advanceTimersByTimeAsync(10));
  expect(screen.getByText("app-api-1")).toBeInTheDocument();
  expect(screen.queryByText("stale-api-1")).toBeNull();
});

it("rail card: hidden by default, summary counts running containers", async () => {
  const s = useSessions.getState().sessions[Object.keys(useSessions.getState().sessions)[0] ?? ""];
  useUi.setState({ railOpen: true, cardsOpen: null });
  useRailPrefs.setState({ collapsed: {}, order: [], hidden: {} });
  render(<Rail tabId="s1" hostId="h1" session={s} />);
  expect(screen.queryByText("Containers")).toBeNull();
  act(() => setHidden(["docker.containers"], false));
  expect(await screen.findByText("4 running", { selector: ".rcard-sum" })).toBeInTheDocument();
});

it("no poll while another region is maximized", async () => {
  registerSideView({ id: "core.files", title: "Files", order: 10, render: () => null });
  const ctx = { tabId: "s1", hostId: "h1", backendId: "b1", route: { Session: "b1" } };
  togglePane(ctx);
  addView(ctx, "core.files");
  addView(ctx, "docker.containers");
  setMax("s1", "core.files");
  view();
  await act(() => vi.advanceTimersByTimeAsync(65_000));
  expect(calls("ps")).toEqual([]);
  act(() => setMax("s1", null));
  await waitFor(() => expect(calls("ps")).toHaveLength(1));
  unregisterSideView("core.files");
});

it("system clean up previews the cascade and runs only the three scoped prunes, in order (P40)", async () => {
  view(true);
  await userEvent.click(await screen.findByRole("button", { name: "Clean up" }));
  await userEvent.click(await screen.findByRole("menuitem", { name: /System clean up/ }));
  const dlg = await screen.findByRole("dialog");
  // acme/job:0.9's only container is stopped: both go.
  expect(await within(dlg).findByText("ghcr.io/acme/job:0.9")).toBeInTheDocument();
  expect(within(dlg).getByText("old-job-1")).toBeInTheDocument();
  expect(within(dlg).queryByText("old_cache")).toBeNull();
  await userEvent.click(within(dlg).getByRole("button", { name: /^Remove 6/ }));
  await waitFor(() =>
    expect(calls("prune")).toEqual([
      ["docker", "container prune -f"],
      ["docker", "image prune -a -f"],
      ["docker", "builder prune -a -f"],
    ]),
  );
});

it("inspect never puts env values, Args or CreateCommand in the page (P41)", async () => {
  view(true);
  await userEvent.click(await screen.findByRole("button", { name: /app-worker-1/ }));
  for (const t of ["Overview", "Environment", "Inspect"]) {
    await userEvent.click(screen.getByRole("tab", { name: t }));
    await screen.findByRole("tabpanel");
    expect(document.body.textContent).not.toMatch(/s3cret|CreateCommand|--token/);
  }
});

it("a partial system clean up says which steps ran", async () => {
  exec.mockImplementation((r: unknown, e: string, command: string, args: string[]) =>
    command === "prune" && args[1] === "image prune -a -f"
      ? Promise.resolve(out("Error: image is being used\n", 1))
      : answer(r, e, command),
  );
  view(true);
  await userEvent.click(await screen.findByRole("button", { name: "Clean up" }));
  await userEvent.click(await screen.findByRole("menuitem", { name: /System clean up/ }));
  const dlg = await screen.findByRole("dialog");
  await userEvent.click(await within(dlg).findByRole("button", { name: /^Remove 6/ }));
  expect(
    await within(dlg).findByText(
      "Removed stopped containers; removing unused images failed: Error: image is being used",
    ),
  ).toBeInTheDocument();
  expect(calls("prune")).toEqual([
    ["docker", "container prune -f"],
    ["docker", "image prune -a -f"],
  ]);
});

it("sudo's command not found is Docker isn't installed", async () => {
  act(() => setOption("docker", "cmd", "sudo -n docker"));
  exec.mockResolvedValue(out("sudo: docker: command not found\n", 1));
  view();
  expect(await screen.findByText("Docker isn't installed")).toBeInTheDocument();
});

it("a refused socket says to join the docker group, never the raw error", async () => {
  exec.mockResolvedValue(
    out(
      'permission denied while trying to connect to the Docker daemon socket at unix:///var/run/docker.sock: Get "http://%2Fvar%2Frun%2Fdocker.sock/v1.47/containers/json": dial unix /var/run/docker.sock: connect: permission denied\n',
      1,
    ),
  );
  view();
  expect(
    await screen.findByText("Can't reach Docker: permission denied — add your user to the docker group"),
  ).toBeInTheDocument();
  expect(document.body.textContent).not.toContain("docker.sock");
  expect(calls("stats")).toEqual([]);
});

/** The local tab ("This device"), up on backend "b9", as the active tab. */
const localTab = () => {
  const id = useSessions.getState().open({ local: true }, undefined, "L");
  useSessions.setState((s) => ({
    sessions: { ...s.sessions, [id]: { ...s.sessions[id]!, tab: "L", state: "up", backendId: "b9" } },
  }));
  useUi.setState({ active: "L" });
  return useSessions.getState().sessions[id]!;
};

it("runs on the local tab whatever the hosts it is limited to, and its menu acts there", async () => {
  // The default where-it-runs is hosts tagged #docker; This device is not a saved host.
  localTab();
  const v = listSideViews().find((x) => x.id === "docker.containers");
  const ctx = { tabId: "L", hostId: null, backendId: "b9", route: null, local: true };
  expect(v?.available?.(ctx)).toBe(true);
  render(<>{v?.render({ ...ctx, maximized: true })}</>);
  await userEvent.click(await screen.findByRole("button", { name: /app-worker-1/ }));
  expect(exec).toHaveBeenCalledWith({ Session: "b9" }, "docker", "ps", ["docker"]);
  await userEvent.click(screen.getByRole("button", { name: "More actions for app-worker-1" }));
  await userEvent.click(await screen.findByRole("menuitem", { name: "Pause" }));
  await waitFor(() => expect(calls("container_action")).toEqual([["docker", "pause", "a71e09c4d2f8"]]));
  expect(exec.mock.calls.every((c) => (c[0] as { Session: string }).Session === "b9")).toBe(true);
  // Open shell starts a local tab whose first input is the exec line.
  await userEvent.click(screen.getByRole("button", { name: "Open shell in app-worker-1" }));
  const opened = Object.values(useSessions.getState().sessions).filter((s) => s.target.local && s.initialInput);
  expect(opened.map((s) => s.initialInput)).toEqual(["docker exec -it 'a71e09c4d2f8' sh\n"]);
});

it("the Containers card runs on the local tab and says this computer", async () => {
  exec.mockResolvedValue(out("", 127));
  useRailPrefs.setState({ collapsed: {}, order: [], hidden: {} });
  act(() => setHidden(["docker.containers"], false));
  const s = localTab();
  render(<Rail tabId="L" hostId={null} session={s} />);
  expect(await screen.findByText("Docker isn't installed")).toBeInTheDocument();
  expect(exec).toHaveBeenCalledWith({ Session: "b9" }, "docker", "ps", ["docker"]);
});

it("detail tabs: roving tabIndex, arrows, Home and End, linked to the panel", async () => {
  view(true);
  await userEvent.click(await screen.findByRole("button", { name: /app-worker-1/ }));
  const first = screen.getByRole("tab", { name: "Overview" });
  expect(first).toHaveAttribute("tabIndex", "0");
  expect(screen.getByRole("tab", { name: "Logs" })).toHaveAttribute("tabIndex", "-1");
  expect(screen.getByRole("tabpanel")).toHaveAttribute("id", first.getAttribute("aria-controls"));
  first.focus();
  await userEvent.keyboard("{ArrowRight}");
  expect(screen.getByRole("tab", { name: "Logs" })).toHaveFocus();
  expect(screen.getByRole("tab", { name: "Logs" })).toHaveAttribute("aria-selected", "true");
  await userEvent.keyboard("{End}");
  expect(screen.getByRole("tab", { name: "Inspect" })).toHaveFocus();
  await userEvent.keyboard("{ArrowRight}");
  expect(first).toHaveFocus();
  await userEvent.keyboard("{End}{Home}");
  expect(first).toHaveFocus();
});

it("failures keep their cause; a dialog's error shows only in the dialog; Down runs once on a double click", async () => {
  exec.mockImplementation((_r: unknown, _e: string, command: string) =>
    command === "inspect"
      ? Promise.resolve(out("", 1))
      : command === "compose_action"
        ? new Promise((r) => setTimeout(() => r(out("Error: no such service\n", 1)), 50))
        : answer(_r, _e, command),
  );
  view(true);
  await userEvent.click(await screen.findByRole("button", { name: /app-worker-1/ }));
  await userEvent.click(screen.getByRole("tab", { name: "Environment" }));
  expect(await screen.findByText("Could not inspect this container: exit 1")).toBeInTheDocument();
  // The maximized header has its own Logs button.
  expect(screen.getByRole("button", { name: "Show logs for app-worker-1" })).toHaveTextContent("Show logs");
  await userEvent.click(screen.getByRole("button", { name: "Show logs for app-worker-1" }));
  expect(screen.getByRole("tab", { name: "Logs" })).toHaveAttribute("aria-selected", "true");
  await userEvent.click(screen.getByRole("button", { name: "More actions for app" }));
  await userEvent.click(await screen.findByRole("menuitem", { name: /Down/ }));
  const dlg = await screen.findByRole("dialog");
  const down = within(dlg).getByRole("button", { name: "Down" });
  fireEvent.click(down);
  fireEvent.click(down);
  expect(await within(dlg).findByText("Error: no such service")).toBeInTheDocument();
  expect(calls("compose_action")).toHaveLength(1);
  expect(screen.queryAllByRole("status").filter((s) => s.textContent?.includes("no such service"))).toEqual([]);
});

// A-09: container rows and compose project headers open their ⋯ lists on right-click and Shift+F10.
const menuNames = () =>
  within(screen.getAllByRole("menu").filter((m) => !m.hasAttribute("data-closed"))[0] ?? document.body)
    .getAllByRole("menuitem")
    .map((i) => i.getAttribute("aria-label") ?? i.textContent);
it("a container row's right-click has its details' ⋯ items; a greyed Pause says why", async () => {
  view();
  const row = await screen.findByRole("button", { name: /app-worker-1/ });
  await userEvent.click(row);
  await userEvent.click(await screen.findByRole("button", { name: "More actions for app-worker-1" }));
  await screen.findByRole("menu");
  const dots = menuNames();
  await userEvent.keyboard("{Escape}");
  await waitFor(() =>
    expect(screen.queryAllByRole("menu").filter((m) => !m.hasAttribute("data-closed"))).toHaveLength(0),
  );
  fireEvent.contextMenu(row);
  await screen.findByRole("menu", { name: "Actions for app-worker-1" });
  expect(menuNames()).toEqual(dots);
  await userEvent.keyboard("{Escape}");
  // A stopped container: Pause is greyed, with its reason as text (P88).
  const stopped = screen
    .getAllByRole("button", { pressed: false })
    .find((b) => b.classList.contains("dk-crow") && b.querySelector(".dk-dot.off"));
  if (!stopped) throw new Error("no stopped container in the fixture");
  stopped.focus();
  await userEvent.keyboard("{Shift>}{F10}{/Shift}");
  const pause = await screen.findByRole("menuitem", { name: "Pause" });
  expect(pause).toHaveAttribute("aria-disabled", "true");
  expect(pause).toHaveAccessibleDescription("The container is not running.");
});

it("a compose project's header right-click opens the project's ⋯ items, also when not maximized", async () => {
  view();
  await screen.findByText("app-api-1");
  fireEvent.contextMenu(group("app"));
  await screen.findByRole("menu", { name: "Actions for project app" });
  expect(menuNames()).toEqual(["Pull images", "Copy compose file path", "Down (stop and remove containers)…"]);
  await userEvent.keyboard("{Escape}");
  // A project without exactly one compose file: its items say why they are greyed.
  fireEvent.contextMenu(group("monitoring"));
  const pull = await screen.findByRole("menuitem", { name: "Pull images" });
  expect(pull).toHaveAccessibleDescription(/Needs exactly one compose file/);
});

it("the local tab never runs sudo: the sudo option runs plain docker there, and Open shell types docker (P103)", async () => {
  act(() => setOption("docker", "cmd", "sudo -n docker"));
  localTab();
  const v = listSideViews().find((x) => x.id === "docker.containers");
  const ctx = { tabId: "L", hostId: null, backendId: "b9", route: null, local: true };
  render(<>{v?.render({ ...ctx, maximized: true })}</>);
  await userEvent.click(await screen.findByRole("button", { name: /app-worker-1/ }));
  expect(calls("images")).not.toHaveLength(0);
  expect(exec.mock.calls.every((c) => (c[3] as string[])[0] === "docker")).toBe(true);
  await userEvent.click(screen.getByRole("button", { name: "Open shell in app-worker-1" }));
  const opened = Object.values(useSessions.getState().sessions).filter((s) => s.target.local && s.initialInput);
  expect(opened.map((s) => s.initialInput)).toEqual(["docker exec -it 'a71e09c4d2f8' sh\n"]);
});

it("ask mode asks for this computer on the local tab, then runs there", async () => {
  setWhere("docker", { mode: "ask" });
  localTab();
  const v = listSideViews().find((x) => x.id === "docker.containers");
  const ctx = { tabId: "L", hostId: null, backendId: "b9", route: null, local: true };
  render(<>{v?.render({ ...ctx, maximized: false })}</>);
  expect(screen.getByText("Run Docker on this computer?")).toBeInTheDocument();
  expect(exec).not.toHaveBeenCalled();
});

it("a poll still in flight makes the next tick skip", async () => {
  exec.mockImplementation(() => new Promise(() => {}));
  view();
  await waitFor(() => expect(calls("ps")).toHaveLength(1));
  await act(() => vi.advanceTimersByTimeAsync(95_000));
  expect(calls("ps")).toHaveLength(1);
});

const imagesTab = async (max = false) => {
  view(max);
  await screen.findByText("app-api-1");
  await userEvent.click(screen.getByRole("button", { name: "Images", pressed: false }));
  return screen.getByRole("table", { name: "Images on this host" });
};

it("Images: Containers | Images; the table lists each image with who uses it (P104)", async () => {
  const t = await imagesTab();
  const rows = within(t).getAllByRole("row");
  expect(
    within(rows[0]!)
      .getAllByRole("columnheader")
      .map((h) => h.textContent),
  ).toEqual(["REPOSITORY:TAG", "SIZE", "CREATED", "USED BY", ""]);
  expect(rows[1]).toHaveTextContent(/^ghcr.io\/acme\/api:1.42.0412 MB4 days agoapp-api-1, app-migrate-1$/);
  expect(rows[4]).toHaveTextContent("<none> · 7d1e0f3a9b2c612 MB3 weeks agoNot used");
  // A digest-only image: its repository, then a dim <none>.
  expect(rows[7]).toHaveTextContent("quay.io/acme/job <none>88 MB2 months agoNot used");
  expect(screen.getByRole("button", { name: "Containers", pressed: false })).toBeInTheDocument();
});

it("Images: an image in use has Remove greyed with why; ⋯ and right-click are the same list", async () => {
  const t = await imagesTab();
  await userEvent.click(within(t).getByRole("button", { name: "More actions for ghcr.io/acme/api:1.42.0" }));
  await screen.findByRole("menu");
  const dots = menuNames();
  expect(dots).toEqual(["Copy ID", "Remove…"]);
  const rm = screen.getByRole("menuitem", { name: "Remove…" });
  expect(rm).toHaveAttribute("aria-disabled", "true");
  expect(rm).toHaveAccessibleDescription("Used by 2 containers — remove them first");
  await userEvent.keyboard("{Escape}");
  await waitFor(() =>
    expect(screen.queryAllByRole("menu").filter((m) => !m.hasAttribute("data-closed"))).toHaveLength(0),
  );
  fireEvent.contextMenu(within(t).getAllByRole("row")[1]!);
  await screen.findByRole("menu", { name: /ghcr.io\/acme\/api:1.42.0$/ });
  expect(menuNames()).toEqual(dots);
  await userEvent.click(screen.getByRole("menuitem", { name: "Remove…" }));
  expect(screen.queryByRole("dialog")).toBeNull();
  expect(calls("image_rm")).toEqual([]);
});

/** Opens row n's Remove… confirm by right-click. */
const removeRow = async (t: HTMLElement, n: number) => {
  fireEvent.contextMenu(within(t).getAllByRole("row")[n]!);
  await userEvent.click(await screen.findByRole("menuitem", { name: "Remove…" }));
  return screen.findByRole("dialog");
};

it("Images (P117): Remove… on a tag that shares its image removes only that tag, by ref", async () => {
  const t = await imagesTab();
  const before = calls("images").length;
  const dlg = await removeRow(t, 2);
  expect(dlg).toHaveAccessibleName("Remove tag ghcr.io/acme/api:1.41.2?");
  expect(dlg).toHaveTextContent("The image stays while 1 other tag uses it.");
  await userEvent.click(within(dlg).getByRole("button", { name: "Remove tag" }));
  await waitFor(() => expect(calls("image_rm")).toEqual([["docker", "ghcr.io/acme/api:1.41.2"]]));
  await waitFor(() => expect(calls("images").length).toBeGreaterThan(before));
});

it("Images (P117): the last tag removes the image by its ref; a dangling image goes by id", async () => {
  const t = await imagesTab();
  let dlg = await removeRow(t, 5);
  expect(dlg).toHaveAccessibleName("Remove image redis:7.4-alpine (41.2 MB)?");
  expect(dlg).toHaveTextContent("ID 9f0e1d2c3b4a. No container uses it.");
  await userEvent.click(within(dlg).getByRole("button", { name: "Remove image" }));
  await waitFor(() => expect(calls("image_rm")).toEqual([["docker", "redis:7.4-alpine"]]));
  await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
  dlg = await removeRow(t, 4);
  expect(dlg).toHaveAccessibleName("Remove image <none> · 7d1e0f3a9b2c (612 MB)?");
  await userEvent.click(within(dlg).getByRole("button", { name: "Remove image" }));
  await waitFor(() => expect(calls("image_rm")).toContainEqual(["docker", "7d1e0f3a9b2c"]));
});

it("Images: Remove unused images… lists each unused image once and the space system df says it frees", async () => {
  await imagesTab();
  await userEvent.click(screen.getByRole("button", { name: "Remove unused images…" }));
  const dlg = await screen.findByRole("dialog", { name: "Remove unused images?" });
  expect(dlg).toHaveTextContent("Removes 5 images not used by any container · frees 1.9 GB");
  const list = within(dlg).getByRole("list", { name: "Images to remove" });
  expect(
    within(list)
      .getAllByRole("listitem")
      .map((l) => l.textContent),
  ).toEqual([
    "ghcr.io/acme/api:1.41.2398 MB",
    "<none> · 7d1e0f3a9b2c612 MB",
    "redis:7.4-alpine41.2 MB",
    "containrrr/watchtower:latest15.6 MB",
    "quay.io/acme/job88 MB",
  ]);
  expect(calls("prune")).toEqual([]);
  await userEvent.click(within(dlg).getByRole("button", { name: "Remove 5 images" }));
  await waitFor(() => expect(calls("prune")).toEqual([["docker", "image prune -a -f"]]));
});

it("Images: without system df the prune preview says frees up to the summed sizes", async () => {
  exec.mockImplementation((r: unknown, e: string, command: string) =>
    command === "system_df" ? Promise.resolve(out("")) : answer(r, e, command),
  );
  await imagesTab();
  await userEvent.click(screen.getByRole("button", { name: "Remove unused images…" }));
  const dlg = await screen.findByRole("dialog", { name: "Remove unused images?" });
  expect(dlg).toHaveTextContent("Removes 5 images not used by any container · frees up to 1.2 GB");
});

it("Images: none at all is an empty state; a failed list says so and the containers still show", async () => {
  READS.images = "";
  view();
  await screen.findByText("app-api-1");
  await userEvent.click(screen.getByRole("button", { name: "Images", pressed: false }));
  expect(await screen.findByText("No images")).toBeInTheDocument();
});

it("Images: a list that fails to read leaves the containers and says so", async () => {
  exec.mockImplementation((r: unknown, e: string, command: string) =>
    command === "images" ? Promise.resolve(out("boom", 1)) : answer(r, e, command),
  );
  view();
  await screen.findByText("app-api-1");
  await userEvent.click(screen.getByRole("button", { name: "Images", pressed: false }));
  expect(await screen.findByText("Could not list the images")).toBeInTheDocument();
});

it("the Containers card counts images", async () => {
  act(() => setHidden(["docker.containers"], false));
  const s = Object.values(useSessions.getState().sessions)[0]!;
  render(<Rail tabId="s1" hostId="h1" session={s} />);
  expect(await screen.findByText("7 images")).toBeInTheDocument();
});
