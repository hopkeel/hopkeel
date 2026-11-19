import { render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { expect, it, vi } from "vitest";

vi.mock("../../bindings", () => ({
  commands: { publicKey: vi.fn(async () => "ssh-ed25519 AAAA test"), deleteKey: vi.fn() },
}));
import { useHosts } from "../../state/hosts";
import { KeysPanel } from "./KeysPanel";

it("KeysPanel delete disabled with reason while in use", async () => {
  useHosts.setState({
    vault: { id: "v", name: "personal" },
    identities: [{ id: "i1", label: "ops", username: "ops", auth_type: "key" }],
    keys: [
      {
        id: "k1",
        label: "ops-2020",
        key_type: "ssh-ed25519",
        fingerprint: "SHA256:abc",
        has_passphrase: false,
        vault: "v",
        used_by: ["i1"],
        hosts: 2,
        created: "2020-01-01",
      },
    ],
  });
  render(<KeysPanel />);
  await userEvent.click(screen.getByRole("row", { name: /ops-2020/ }));
  expect(screen.getByRole("button", { name: "Delete" })).toBeDisabled();
  expect(screen.getByRole("button", { name: "Rotate…" })).toBeEnabled();
  expect(screen.getByText("Can't delete while an identity uses it.")).toBeInTheDocument();
});
