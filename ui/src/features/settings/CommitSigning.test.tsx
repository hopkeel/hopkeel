import { render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, expect, it, vi } from "vitest";
import type { CommitSigningDto } from "../../bindings";

const FP = "SHA256:a9TmWq4L7yKdzE1sQx0pVb3nR8cJ2hLfYtUoMwEiGkA";
const info = vi.fn<() => Promise<CommitSigningDto>>();
vi.mock("../../bindings", () => ({
  commands: {
    passphraseAgeDays: async () => 3,
    twoStepStatus: async () => ({ on: false, set_up_at: null }),
    commitSigning: () => info(),
  },
}));
const copied = vi.fn<(t: string) => Promise<void>>();
vi.mock("../../app/clipboard", () => ({ copyText: (t: string) => copied(t) }));
const opened = vi.fn();
vi.mock("../vaults/store", () => ({ openVault: (...a: unknown[]) => opened(...a) }));
import { Security } from "./Security";
import { grouped } from "./CommitSigning";

beforeEach(() => {
  info.mockReset();
  info.mockResolvedValue({
    algorithm: "ed25519",
    fingerprint: FP,
    vaults: [{ vault_id: "v1", vault: "Platform team", admins: "Priya (2 devices), You" }],
  });
  copied.mockReset();
  copied.mockResolvedValue();
  opened.mockReset();
});

it("security_signing_section_matches_board", async () => {
  render(<Security />);
  expect(screen.getByRole("heading", { name: "Commit signing" })).toBeInTheDocument();
  // This device's key: its kind, where it lives, the fingerprint in groups, and Copy.
  expect(
    await screen.findByText("ed25519 · made on this device; the private half never leaves it."),
  ).toBeInTheDocument();
  expect(screen.getByText(grouped(FP))).toBeInTheDocument();
  expect(grouped(FP)).toBe("SHA256:a9Tm Wq4L 7yKd zE1s Qx0p Vb3n R8cJ 2hLf YtUo MwEi GkA");
  // Sign every commit: on, read-only, with its reason as its description.
  const sw = screen.getByRole("switch", { name: "Sign every commit" });
  expect(sw).toHaveAttribute("aria-checked", "true");
  expect(sw).toHaveAttribute("aria-disabled", "true");
  expect(sw).toHaveAccessibleDescription(
    "Always on: members verify every change by its signature, so it can't be turned off.",
  );
  await userEvent.click(sw);
  expect(sw).toHaveAttribute("aria-checked", "true");
  // Trusted admins per vault, with a way to Members & access.
  expect(
    screen.getByText("Platform team: Priya (2 devices), You. Changed only by an admin's signed commit."),
  ).toBeInTheDocument();
  const members = screen.getByRole("button", { name: "Members & access" });
  expect(members).toHaveAccessibleDescription(/^Platform team: Priya/);
  await userEvent.click(members);
  expect(opened).toHaveBeenCalledWith("v1", "members");
});

it("Copy copies the raw fingerprint and says so", async () => {
  render(<Security />);
  await userEvent.click(await screen.findByRole("button", { name: "Copy signing key fingerprint" }));
  expect(copied).toHaveBeenCalledWith(FP);
  expect(within(screen.getByRole("status")).getByText("Signing key fingerprint copied")).toBeInTheDocument();
});

it("says when there is no team vault", async () => {
  info.mockResolvedValue({ algorithm: "ed25519", fingerprint: FP, vaults: [] });
  render(<Security />);
  expect(await screen.findByText("No team vaults yet.")).toBeInTheDocument();
  expect(screen.queryByRole("button", { name: "Members & access" })).not.toBeInTheDocument();
});
