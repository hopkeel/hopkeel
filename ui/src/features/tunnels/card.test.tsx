import { render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { expect, it, vi } from "vitest";
import { row } from "./testRows";

const commands = vi.hoisted(() => ({ startTunnel: vi.fn(async () => "run1"), stopTunnel: vi.fn(async () => null) }));
vi.mock("../../bindings", () => ({ commands, TUNNEL_EVENT: "tunnel" }));
vi.mock("@tauri-apps/api/core", () => ({
  Channel: class {
    onmessage: (m: unknown) => void = () => {};
  },
}));
import { tunnelsCard } from "./card";
import { useTunnels } from "./store";

it("rail rows: Start and Retry are icons (as on the Tunnels tab), Stop is text, state shows as text", async () => {
  useTunnels.setState({
    rows: [
      row({ id: "a", label: "pg", state: "up", run_id: "r1" }),
      row({ id: "b", label: "web", state: "error", error: "Server refused the remote port" }),
      row({ id: "c", label: "socks" }),
    ],
  });
  // why: render only reads the host's id and the session's target.
  const ctx = { host: { id: "h1" }, session: null } as unknown as Parameters<typeof tunnelsCard.render>[0];
  render(<>{tunnelsCard.render(ctx)}</>);
  expect(screen.getByRole("button", { name: "Stop pg" })).toHaveTextContent("Stop");
  const retry = screen.getByRole("button", { name: "Retry web" });
  expect(retry).toHaveTextContent("");
  expect(retry.querySelector("path")).toHaveAttribute("d", "M3 8a5 5 0 1 1 1.5 3.5M3 12V8.5h3.5");
  expect(screen.getByRole("button", { name: "Start socks" })).toHaveTextContent("");
  expect(screen.getByText("Error")).toBeInTheDocument();
  await userEvent.click(retry);
  expect(commands.startTunnel).toHaveBeenCalled();
});
