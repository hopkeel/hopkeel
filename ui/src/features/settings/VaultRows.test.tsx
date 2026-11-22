import { render, screen } from "@testing-library/react";
import { expect, it } from "vitest";
import { useHosts } from "../../state/hosts";
import { VaultRows } from "./VaultRows";

const row = { vault_id: "t1", name: "ARIA Team Vault", secrets: 0, waiting: 2, error: null, state: null };

it("an added device waits for an admin in a vault where only admins change keys and passwords", () => {
  useHosts.setState({
    vaults: [{ id: "t1", name: "ARIA Team Vault", role: "member", admin_only_secrets: true }] as never,
  });
  const { unmount } = render(<VaultRows rows={[row]} added />);
  expect(screen.getByText("Waiting for an admin to approve this device in ARIA Team Vault.")).toBeInTheDocument();
  unmount();
  // Rule off: the editors may re-encrypt too.
  useHosts.setState({
    vaults: [{ id: "t1", name: "ARIA Team Vault", role: "member", admin_only_secrets: false }] as never,
  });
  render(<VaultRows rows={[row]} added />);
  expect(screen.getByText("Done · 2 secrets wait for an admin or editor to re-encrypt")).toBeInTheDocument();
  useHosts.setState({ vaults: [] });
});
