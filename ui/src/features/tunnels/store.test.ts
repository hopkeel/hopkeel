import { expect, it, vi } from "vitest";

const { commands } = vi.hoisted(() => ({ commands: { listTunnels: vi.fn(async () => []) } }));
vi.mock("../../bindings", () => ({ commands, TUNNEL_EVENT: "tunnel" }));
vi.mock("@tauri-apps/api/core", () => ({
  Channel: class {
    onmessage: (m: unknown) => void = () => {};
  },
}));
vi.mock("@tauri-apps/api/event", () => ({ listen: async () => () => {} }));
import { apply, uptime } from "./store";

const status = (run_id: string) => ({
  run_id,
  tunnel_id: "gone",
  host_id: "h1",
  state: "up" as const,
  bound_port: 1,
  error: null,
  up_since: null,
  up: 1,
  down: 1,
});

it("an unknown status reloads the list at most once per run", async () => {
  apply(status("r1"));
  apply(status("r1"));
  apply(status("r1"));
  await Promise.resolve();
  expect(commands.listTunnels).toHaveBeenCalledTimes(1);
  apply(status("r2"));
  expect(commands.listTunnels).toHaveBeenCalledTimes(2);
});

it("uptime reads as on board 7", () => {
  expect(uptime(0, 14 * 60 + 59)).toBe("up 14m");
  expect(uptime(0, 2 * 3600 + 14 * 60)).toBe("up 2h 14m");
});

it("a listener that cannot subscribe is reported, not left unhandled", async () => {
  const ev = await import("@tauri-apps/api/event");
  vi.spyOn(ev, "listen").mockRejectedValueOnce(new Error("no IPC"));
  const { listenTunnels, useTunnels } = await import("./store");
  const un = listenTunnels();
  await vi.waitFor(() => expect(useTunnels.getState().error).toBe("Tunnel updates are unavailable: no IPC"));
  un();
});
