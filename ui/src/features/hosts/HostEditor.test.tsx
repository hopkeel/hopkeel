import { render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { expect, it, vi } from "vitest";

const empty = { identity: null, jump: null, env: null, startup_snippet: null, terminal: null };
vi.mock("../../bindings", () => ({
  commands: {
    getHost: vi.fn(async () => ({ id: "h1", label: "db-5", hostname: "10.20.4.15", port: null, folder: ["prod", "replicas"], identity: null, jump: null, env: {}, startup_snippet: null, tags: [], terminal: null })),
    getFolderSettings: vi.fn(async (f: string[]) => (f.join("/") === "prod" ? { ...empty, identity: "i1" } : empty)),
    saveHost: vi.fn(async () => "h1"),
  },
}));
import { useHosts } from "../../state/hosts";
import { HostEditor } from "./HostEditor";

it("HostEditor shows inherited source and Override toggles", async () => {
  useHosts.setState({ identities: [{ id: "i1", label: "ops", username: "ops", auth_type: "key" }], hosts: [], vault: { id: "v", name: "personal" } });
  render(<HostEditor hostId="h1" folder={[]} onClose={() => {}} />);
  const row = await screen.findByRole("group", { name: "Identity" });
  expect(row).toHaveTextContent("ops");
  expect(row).toHaveTextContent("From prod");
  await userEvent.click(screen.getByRole("button", { name: "Override Identity" }));
  expect(screen.getByRole("button", { name: "Reset Identity to inherited" })).toBeInTheDocument();
  expect(screen.getByRole("group", { name: "Identity" })).toHaveTextContent("Set here · overrides prod: ops");
});
