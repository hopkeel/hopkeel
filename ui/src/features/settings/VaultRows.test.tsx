import { render, screen } from "@testing-library/react";
import { expect, it } from "vitest";
import { VaultRows } from "./VaultRows";

const row = { vault_id: "t1", name: "ARIA Team Vault", secrets: 0, waiting: 2, error: null, state: null };

it("secrets a device couldn't re-encrypt wait for another member", () => {
  render(<VaultRows rows={[row]} />);
  expect(screen.getByText("Done · 2 secrets wait for another member to re-encrypt")).toBeInTheDocument();
});
