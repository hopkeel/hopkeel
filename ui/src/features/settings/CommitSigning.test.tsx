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
    myKeys: async () => ({ name: "Marco", devices: [], fingerprint: "", recovery: "SHA256:Rc7v" }),
    pendingRecoveryUpdates: async () => [],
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
  expect(screen.getByRole("heading", { name: "Change signing" })).toBeInTheDocument();
  // This device's key: its kind, where it lives, the fingerprint in groups, and Copy.
  expect(
    await screen.findByText("ed25519 · made on this device; the private half never leaves it."),
  ).toBeInTheDocument();
  expect(screen.getByText(grouped(FP))).toBeInTheDocument();
  expect(grouped(FP)).toBe("SHA256:a9Tm Wq4L 7yKd zE1s Qx0p Vb3n R8cJ 2hLf YtUo MwEi GkA");
  // Sign every change: on, read-only, with its reason as its description.
  const sw = screen.getByRole("switch", { name: "Sign every change" });
  expect(sw).toHaveAttribute("aria-checked", "true");
  expect(sw).toHaveAttribute("aria-disabled", "true");
  expect(sw).toHaveAccessibleDescription(
    "Always on: members verify every change by its signature, so it can't be turned off.",
  );
  await userEvent.click(sw);
  expect(sw).toHaveAttribute("aria-checked", "true");
  // Trusted admins per vault, with a way to Members & access.
  expect(
    screen.getByText("Platform team: Priya (2 devices), You. Changed only by an admin's signed change."),
  ).toBeInTheDocument();
  const members = screen.getByRole("button", { name: "Members & access" });
  expect(members).toHaveAccessibleDescription(/^Platform team: Priya/);
  await userEvent.click(members);
  expect(opened).toHaveBeenCalledWith("v1", "members");
});

it("Copy copies the raw fingerprint and says so, again on a second Copy; a failure is an alert", async () => {
  render(<Security />);
  const copy = await screen.findByRole("button", { name: "Copy signing key fingerprint" });
  await userEvent.click(copy);
  expect(copied).toHaveBeenCalledWith(FP);
  const first = within(screen.getByRole("status")).getByText("Signing key fingerprint copied");
  // The same words again are a new node in the status region, so they are announced again.
  await userEvent.click(copy);
  const second = within(screen.getByRole("status")).getByText("Signing key fingerprint copied");
  expect(second).not.toBe(first);
  copied.mockRejectedValueOnce(new Error("denied"));
  await userEvent.click(copy);
  expect(await screen.findByRole("alert")).toHaveTextContent("The fingerprint couldn't be copied.");
});

it("says when there is no team vault", async () => {
  info.mockResolvedValue({ algorithm: "ed25519", fingerprint: FP, vaults: [] });
  render(<Security />);
  expect(await screen.findByText("No team vaults yet.")).toBeInTheDocument();
  expect(screen.queryByRole("button", { name: "Members & access" })).not.toBeInTheDocument();
});
